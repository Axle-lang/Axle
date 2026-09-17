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
//!    - Written, from inside a loop, into a slot that outlives the
//!      iteration — a parameter, or a local declared outside that loop
//!      (`prev = cur`). Stack promotion gives the whole loop ONE reused
//!      entry-block alloca, so the next iteration's re-initialisation
//!      would be what the outer slot reads back
//!      (`collector::EscapeCollector::outlives_iteration`)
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
mod owned_stack;
mod owned_util;
mod promoter;
mod seal;
mod stamp;
#[cfg(test)]
mod tests;

use axle_hir::{HirExprKind, HirProgram, HirVisitMut};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use arena::promote_arena_allocations;
use collector::collect_escaped_block;
use promoter::StackPromoter;
use stamp::EscapeStamper;

/// The `let`-init origin map both escape walkers key their reassignment
/// reconciliation on, re-exported for the passes downstream of this one.
pub(in crate::hir_passes) use origin::{OriginMap, OriginVariants};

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
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => Some(&f.receiver),
        HirExprKind::Index(i) => Some(&i.receiver),
        _ => None,
    }
}

/// Rewrite all non-escaped `HeapAlloc` nodes in `program` to
/// `StackAlloc`, then promote remaining scope-only-escaping allocs
/// to `ArenaAlloc`.
///
/// Called from `build_with_ctx` after the full HIR is built.
/// Splits `program` so `stdlib_handle_classes` can be borrowed
/// while function / lambda bodies are iterated mutably.
/// **Mandatory.** Stamp every allocation and closure with whether it outlives
/// the scope that made it ([`axle_hir::AllocEscape`]).
///
/// Runs over every body, including the ones [`promote_stack_allocations`]
/// declines to rewrite: the fact is what `drop_insertion` reads to decide who
/// owes a release, and an unanswered site leaves it choosing between a leak and
/// a double free with nothing to choose on. See [`stamp`].
pub(crate) fn stamp_escapes(program: &mut HirProgram) {
    let facts = OwnershipFacts::build(program);
    let HirProgram {
        functions, lambdas, ..
    } = &mut *program;
    for function in functions.iter_mut() {
        let escaped = collect_escaped_block(&function.body, &facts);
        EscapeStamper::new(escaped).visit_block(&mut function.body);
    }
    for lambda in lambdas.iter_mut() {
        let escaped = collect_escaped_block(&lambda.body, &facts);
        EscapeStamper::new(escaped).visit_block(&mut lambda.body);
    }
}

pub(crate) fn promote_stack_allocations(program: &mut HirProgram) {
    let facts = OwnershipFacts::build(program);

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
            // bugs — async values stay on the owned heap. The *stamp* is
            // still there, so `drop_insertion` is not left guessing.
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
            StackPromoter::new(stdlib_handle_classes).visit_block(&mut function.body);
        }
        for lambda in lambdas.iter_mut() {
            StackPromoter::new(stdlib_handle_classes).visit_block(&mut lambda.body);
        }
    }

    // Between the two passes: an inlined container the stack pass just made
    // `StackAlloc` is frame-confined, so its single-write owned-heap leaf
    // children belong on the stack with it (SROA dissolves them) rather than
    // in the arena (opaque to LLVM). Rewrites those children to `StackAlloc`
    // and records the container so `drop_insertion` elides its destructor.
    // Runs before the arena pass so the promoted children — now `StackAlloc`
    // — are invisible to the `HeapAlloc`-only arena rewriter.
    owned_stack::promote_owned_children_to_stack(program);

    // Second pass: surviving HeapAllocs whose only escape is
    // scope-local → ArenaAlloc. Reuses the same facts, including the
    // per-class constructor ownership a `new Class(..)` allocation needs
    // (it carries no static call target to resolve through the method table).
    promote_arena_allocations(program, &facts);
}
