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
//!    - Passed as an argument to a call the callee retains (an `own`
//!      param, an unknown target, or ANY argument of an `async`
//!      callee — async args move into a persistent coroutine frame,
//!      so the borrow/mut convention does not bound their lifetime)
//!    - Stored in a struct field (via field assignment or `StructInit`)
//!    - Moved into an enum payload (`EnumCtor` — owned by the enum,
//!      freed by its teardown)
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
use axle_hir::{HirFunctionKind, HirProgram, HirVisitMut};

use collector::collect_escaped_block;
use promoter::StackPromoter;

/// Peel a field / element read to the container it projects out of, when the
/// read's value could dangle if the container were freed: `obj.field` /
/// `arr[i]` (and the null-safe `obj?.field`) yield the `receiver`; anything
/// else — or a value that cannot dangle — yields `None`. Both escape walkers
/// (the stack-promotion `collector::mark_if_heap` and the arena `FrameWalker`)
/// recurse into this receiver so a field value that escapes — returned,
/// thrown, or captured by `spawn` — keeps its *container* heap-resident: the
/// container owns the field's allocation, and a stack/arena promotion would
/// fire its destructor at scope exit and free that allocation while the
/// escapee still points at it (a use-after-free, e.g. a worker thread reading
/// `job.dayState` after `job` was dropped).
///
/// The guard is the field value's type: a **by-value scalar** read
/// (`i32`/`f64`/`bool`/`char`/…) copies a self-contained value that cannot
/// alias the container's storage, so the container stays promotable — the
/// `escape_runs_before_slot_class` invariant locks this (`return b.value` over
/// a scalar field must still stack-promote `new Box(42)`). Only a
/// pointer-/buffer-bearing value (a class pointer, `string`, array, …) can
/// outlive the container as a dangling reference, so only those peel.
pub(super) fn peel_escape_receiver(expr: &axle_hir::HirExpr) -> Option<&axle_hir::HirExpr> {
    if expr.ty.is_by_value_scalar() {
        return None;
    }
    match &expr.kind {
        axle_hir::HirExprKind::Field(f) | axle_hir::HirExprKind::SafeField(f) => Some(&f.receiver),
        axle_hir::HirExprKind::Index(i) => Some(&i.receiver),
        _ => None,
    }
}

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

/// Per-class constructor *value*-parameter ownership, indexed by
/// `TypeId.0`. The implicit `self` receiver (param 0) is dropped, so
/// `args[i]` of a `new Class(..)` allocation maps to entry `[i]`. The
/// inner vec is empty for a class with no constructor (a degenerate
/// shape an allocation never targets). A `new Class(..)` allocation
/// carries no static call target, so the arena escape walker reads this
/// to apply the same ownership convention to a constructor argument that
/// [`callee_retains_arg`] applies to a plain call: an `own` argument
/// moved into the new object is freed by `libc::free` (the object's
/// destructor, or the constructor itself), so it must stay heap-resident
/// and never be tied to the (possibly arena/stack) container's lifetime.
pub(super) type CtorOwnershipMap = Vec<Vec<OwnershipKind>>;

/// Snapshot each class's constructor value-parameter ownership, indexed
/// by `TypeId.0`. Built once per arena-pass invocation so the
/// per-allocation lookup is O(1). See [`CtorOwnershipMap`].
pub(super) fn build_ctor_ownership(program: &HirProgram) -> CtorOwnershipMap {
    let mut map: CtorOwnershipMap = vec![Vec::new(); program.types.len()];
    for f in &program.functions {
        let HirFunctionKind::Constructor { class, .. } = f.kind else {
            continue;
        };
        if let Some(slot) = map.get_mut(class.0 as usize) {
            // Param 0 is the implicit `self` receiver; the value
            // arguments of a `new Class(..)` allocation start at param 1.
            *slot = f.params.iter().skip(1).map(|p| p.ownership).collect();
        }
    }
    map
}

/// `true` when the constructor of `class` keeps ownership of value
/// argument `i` past return — its parameter is `own`
/// ([`OwnershipKind::retains_argument`]). A class with no recorded
/// constructor entry, or an out-of-range index, is `false`: the value is
/// a `borrow` / inline aggregate child that may share the container's
/// (arena/stack) lifetime. The arena escape walker reads this exactly as
/// [`callee_retains_arg`] reads a plain call's ownership.
pub(super) fn ctor_retains_arg(class: u32, i: usize, ctor_ownership: &CtorOwnershipMap) -> bool {
    ctor_ownership
        .get(class as usize)
        .and_then(|params| params.get(i))
        .map(|k| k.retains_argument())
        .unwrap_or(false)
}

/// Per-callee "is this function `async`?" flag indexed by
/// `FunctionId.0`. An `async` callee materialises its parameters into a
/// heap coroutine frame that the caller's `Future` owns and that
/// survives the synchronous return of the call site; the declared
/// `borrow` / `mut` calling convention does not bound the argument's
/// lifetime there. The escape passes consult this to keep every
/// argument of an async call heap-resident — see
/// [`callee_retains_arg_async`].
pub(super) type CalleeAsyncMap = Vec<bool>;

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

/// Snapshot each function's `is_async` flag, indexed by `FunctionId.0`.
/// Built once per escape-pass invocation so the per-function inner loop
/// can answer "is callee f async?" in O(1). Only the escape passes need
/// this — `drop_insertion` reasons about the synchronous move/free
/// convention, which the async frame does not change.
pub(super) fn build_async_table(program: &HirProgram) -> CalleeAsyncMap {
    program.functions.iter().map(|f| f.is_async).collect()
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

/// The escape-pass variant of [`callee_retains_arg`]: an `async` callee
/// retains EVERY argument regardless of the declared ownership, because
/// the argument is moved into a heap coroutine frame owned by the
/// caller's `Future` and outliving the synchronous return of the call
/// site (the borrow/mut convention does not bound its lifetime there).
/// For a non-async callee this is exactly [`callee_retains_arg`].
///
/// Strictly more conservative than the ownership-only resolver — it can
/// only widen the heap-resident set, never shrink it — so promoting an
/// async call's argument can never be wrongly enabled.
pub(super) fn callee_retains_arg_async(
    fid: Option<u32>,
    i: usize,
    callee_ownership: &CalleeOwnershipMap,
    callee_async: &CalleeAsyncMap,
) -> bool {
    if let Some(fid) = fid {
        if callee_async.get(fid as usize).copied().unwrap_or(true) {
            return true;
        }
    }
    callee_retains_arg(fid, i, callee_ownership)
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
    let callee_async = build_async_table(program);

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
            // A body reconstructed from a precompiled generic stdlib class
            // already had escape analysis run at stdlib build time; its drop
            // statements were placed against the un-promoted shape. Promoting
            // a `HeapAlloc` to `StackAlloc` here would desync that cleanup
            // (free of a stack pointer / missing drop) — same reason
            // `drop_insertion` / `refcount_balance` skip it.
            if function.carried_body {
                continue;
            }
            let escaped = collect_escaped_block(
                &function.body,
                &callee_ownership,
                &method_fids,
                &callee_async,
            );
            StackPromoter::new(escaped, stdlib_handle_classes).visit_block(&mut function.body);
        }
        for lambda in lambdas.iter_mut() {
            let escaped =
                collect_escaped_block(&lambda.body, &callee_ownership, &method_fids, &callee_async);
            StackPromoter::new(escaped, stdlib_handle_classes).visit_block(&mut lambda.body);
        }
    }

    // Second pass: surviving HeapAllocs whose only escape is
    // scope-local → ArenaAlloc. Reuses the same lookup tables, plus the
    // per-class constructor ownership a `new Class(..)` allocation needs
    // (it carries no static call target to resolve through `method_fids`).
    let ctor_ownership = build_ctor_ownership(program);
    promote_arena_allocations(
        program,
        &callee_ownership,
        &method_fids,
        &callee_async,
        &ctor_ownership,
    );
}
