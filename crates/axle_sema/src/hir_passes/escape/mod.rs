//! HIR-based escape analysis + stack promotion.
//!
//! Runs after the initial AST→HIR lowering to rewrite `HeapAlloc`
//! nodes to `StackAlloc` for objects that provably don't escape
//! their declaring function. Allocation decisions are grounded in
//! the HIR rather than the AST.
//!
//! Two passes per function body:
//!
//! 1. **Escape collection** ([`collector::collect_escaped_block`])
//!    — read-only `HirVisit` walk. Marks the `HirNodeId` of each
//!    `HeapAlloc` that appears in a position that forces it to
//!    outlive its declaring scope:
//!    - Returned from the function / block tail expression
//!    - Thrown (propagates out of the function)
//!    - Passed as an argument to a call (conservative: callee may
//!      store it)
//!    - Stored in a struct field (via field assignment or `StructInit`)
//!    - Placed in a collection (`ArrayInit`, `TupleInit`)
//!    - Passed to `spawn` (crosses task boundary)
//!    - Bound to a `try-resources` declaration
//!    - Materialised as a value-position branch of any conditional
//!      form — either branch of a `Ternary` / `If`, any arm body of a
//!      `Match`, or either operand of a `??` (NullCoalesce) — routed
//!      through `HirExpr::for_each_conditional_branch`
//!
//! 2. **Stack promotion** ([`promoter::StackPromoter`] via
//!    `HirVisitMut`) — in-place rewrite. For every `HeapAlloc`
//!    whose `HirNodeId` is **not** in the escaped set, replace the
//!    kind with `StackAlloc`. The `ty` annotation is kept as-is:
//!    codegen dispatches on kind, not on type.

mod arena;
mod collector;
mod origin;
mod promoter;
#[cfg(test)]
mod tests;

use arena::promote_arena_allocations;
pub(in crate::hir_passes) use origin::{OriginMap, OriginVariants};

use axle_common::OwnershipKind;
use axle_hir::expr::HirCallTarget;
use axle_hir::{HirProgram, HirVisitMut};

use collector::collect_escaped_block;
use promoter::StackPromoter;

/// Per-callee ownership map indexed by `FunctionId.0`. Built once
/// per pass so the per-function inner loop can answer "is param i
/// of callee f Borrowed?" in O(1) without re-borrowing the
/// `functions` vec (which we already split mutably).
pub(super) type CalleeOwnershipMap = Vec<Vec<OwnershipKind>>;

/// Class-method dispatch table indexed by `TypeId.0`. Each inner
/// vec holds the `FunctionId.0` for `MethodId.0` slots in the
/// class's method table. Lets the escape collector resolve
/// `HirCallTarget::Method { class, method }` to a
/// `FunctionId` and consult [`CalleeOwnershipMap`] uniformly with
/// the `Function` case.
pub(super) type MethodFidMap = Vec<Vec<u32>>;

/// Build the `(callee_ownership, method_fids)` lookup pair both
/// the stack and arena promotion passes consume. Snapshotted once
/// per top-level pass invocation so each per-function inner loop
/// stays O(1) instead of re-borrowing `program.functions` /
/// `program.types`.
pub(super) fn build_lookup_tables(program: &HirProgram) -> (CalleeOwnershipMap, MethodFidMap) {
    let callee_ownership: CalleeOwnershipMap = program
        .functions
        .iter()
        .map(|f| f.params.iter().map(|p| p.ownership).collect())
        .collect();
    let method_fids: MethodFidMap = program
        .types
        .iter()
        .map(|(_, def)| match def {
            axle_hir::HirTypeDef::Class { methods, .. } => {
                methods.iter().map(|fid| fid.0).collect()
            }
            _ => Vec::new(),
        })
        .collect();
    (callee_ownership, method_fids)
}

/// Resolve a call target to its concrete `FunctionId.0`, or `None` for a
/// target with no static `HirParameter` list (constructor / builtin /
/// vector-builtin / lambda / import) — for those the conservative
/// "retains" default applies. Shared by every pass that reasons about
/// per-argument callee ownership so the resolution can't drift.
pub(super) fn resolve_call_fid(target: &HirCallTarget, method_fids: &MethodFidMap) -> Option<u32> {
    match target {
        HirCallTarget::Function(fid) => Some(fid.0),
        HirCallTarget::Method { class, method } => method_fids
            .get(class.0 as usize)
            .and_then(|m| m.get(method.0 as usize))
            .copied(),
        _ => None,
    }
}

/// `true` when callee `fid` keeps ownership of argument `i` past return —
/// its parameter is `own` (`OwnershipKind::retains_argument`), not
/// borrowed / mutable. An unknown callee (`None`) or out-of-range index is
/// conservatively `true`.
///
/// The escape passes read this as "the arg may escape the caller's frame";
/// `drop_insertion::collect_moved_out` reads it as "the arg is moved, the
/// callee frees it". Both rest on the same fact — the callee retains the
/// argument — so the resolution lives here once.
pub(super) fn callee_retains_arg(
    fid: Option<u32>,
    i: usize,
    callee_ownership: &CalleeOwnershipMap,
) -> bool {
    let Some(fid) = fid else {
        return true;
    };
    let Some(params) = callee_ownership.get(fid as usize) else {
        return true;
    };
    params.get(i).map(|k| k.retains_argument()).unwrap_or(true)
}

/// Rewrite all non-escaped `HeapAlloc` nodes in `program` to
/// `StackAlloc`, then promote remaining scope-only-escaping allocs
/// to `ArenaAlloc`.
///
/// Called from `build_with_ctx` after the full HIR is built.
/// Splits `program` so `stdlib_handle_classes` can be borrowed
/// while function / lambda bodies are iterated mutably.
pub(crate) fn promote_stack_allocations(program: &mut HirProgram) {
    let (callee_ownership, method_fids) = build_lookup_tables(program);

    {
        let HirProgram {
            functions,
            lambdas,
            stdlib_handle_classes,
            ..
        } = &mut *program;
        for function in functions.iter_mut() {
            // An async body suspends by returning: a stack/arena
            // promotion would die at every suspend-return while the
            // value lives on in the frame. Skip the whole class of
            // bugs — async values stay on the owned heap.
            if function.is_async {
                continue;
            }
            let escaped = collect_escaped_block(&function.body, &callee_ownership, &method_fids);
            StackPromoter::new(escaped, stdlib_handle_classes).visit_block(&mut function.body);
        }
        for lambda in lambdas.iter_mut() {
            let escaped = collect_escaped_block(&lambda.body, &callee_ownership, &method_fids);
            StackPromoter::new(escaped, stdlib_handle_classes).visit_block(&mut lambda.body);
        }
    }

    // Second pass: surviving HeapAllocs whose only escape is
    // scope-local → ArenaAlloc. Reuses the same lookup tables.
    promote_arena_allocations(program, &callee_ownership, &method_fids);
}
