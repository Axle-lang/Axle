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
//!    - Materialised as either branch of a `Ternary` / `If`
//!      expression
//!
//! 2. **Stack promotion** ([`promoter::StackPromoter`] via
//!    `HirVisitMut`) — in-place rewrite. For every `HeapAlloc`
//!    whose `HirNodeId` is **not** in the escaped set, replace the
//!    kind with `StackAlloc`. The `ty` annotation is kept as-is:
//!    codegen dispatches on kind, not on type.

mod collector;
mod promoter;
#[cfg(test)]
mod tests;

use axle_common::OwnershipKind;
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
/// the `Function` case (S-08 audit refinement).
pub(super) type MethodFidMap = Vec<Vec<u32>>;

/// Rewrite all non-escaped `HeapAlloc` nodes in `program` to `StackAlloc`.
///
/// Called from `build_with_ctx` after the full HIR is built.
/// Splits `program` so `stdlib_handle_classes` can be borrowed
/// while function / lambda bodies are iterated mutably.
pub fn promote_stack_allocations(program: &mut HirProgram) {
    // Snapshot the callee param ownership once. This unblocks the
    // per-function loop from re-borrowing `program.functions`
    // immutably while it already holds a mutable borrow.
    let callee_ownership: CalleeOwnershipMap = program
        .functions
        .iter()
        .map(|f| f.params.iter().map(|p| p.ownership).collect())
        .collect();

    // Build a TypeId → method-FunctionId table so the collector
    // can resolve `HirCallTarget::Method { class, method }` to a
    // FunctionId and consult `callee_ownership` uniformly.
    // Non-class types fill an empty vec — the lookup is bounds-checked.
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

    let HirProgram {
        functions,
        lambdas,
        stdlib_handle_classes,
        ..
    } = program;
    for function in functions.iter_mut() {
        let escaped = collect_escaped_block(&function.body, &callee_ownership, &method_fids);
        StackPromoter::new(escaped, stdlib_handle_classes).visit_block(&mut function.body);
    }
    for lambda in lambdas.iter_mut() {
        let escaped = collect_escaped_block(&lambda.body, &callee_ownership, &method_fids);
        StackPromoter::new(escaped, stdlib_handle_classes).visit_block(&mut lambda.body);
    }
}
