//! Escape analysis + stack promotion.
//!
//! Two passes over the shared `OwnershipFacts`, plus the arena and owned-child
//! sub-passes. [`collector::collect_escaped_block`] is a read-only `HirVisit` walk
//! that stamps `AllocEscape` on every `HeapAlloc` in a position forcing it to
//! outlive its scope; [`promoter::StackPromoter`] is the `HirVisitMut` rewrite
//! that turns each `Confined` one into `StackAlloc`, keeping its `ty` — codegen
//! dispatches on kind, not type, so the type is untouched.
//!
//! # The contract the argument rule rests on
//!
//! An allocation passed as a call or constructor argument stays promotable
//! unless the callee keeps it — the retention facts answer `own`, an `async`
//! frame, or a body that parks the value past the call. The `async` frame is
//! read through the door `drop_insertion` files releases from
//! (`CallMoves::argument_holders`), so an argument an awaited call leaves with
//! its caller is stamped as the caller's. That reading holds only
//! because a `Borrowed` / `Mutable` parameter's referent **does not survive the
//! call**. Survival, not immutability, is what it turns on: `Borrowed`,
//! `Mutable` and `own` share one axis (`OwnershipKind`), and a callee may write
//! *through* a class reference or a `mut self` it does not own, so the statement
//! owed is that the referent does not outlive the call — not that the callee
//! never mutates it. The property belongs to the borrow-escape check
//! (`hir_checks::ownership::borrow_escape`, E0513), which refuses any body that
//! returns such a binding or stores it into a field, an array element or through
//! a pointer — a `borrow` parameter parked in a surviving field does not
//! compile. Withdraw it and a callee keeps a referent the caller's frame has
//! already promoted and reused.
//!
//! # The two tiers below the stack
//!
//! [`arena`] promotes the frame-confined remainder inside an arena-using function;
//! [`owned_stack`] follows an inlined container's tier so an owned child never
//! outlives or underlives it, and [`owned_arena`] does the same for a container
//! the arena takes, on the gate [`owned_graph`] shares between the two. Both run
//! after the stack pass and read the same alias graph through [`OriginMap`].
//!
//! Entry: pre-check, after `ctor_inline`, before the safety walkers. Exit: every
//! `HeapAlloc` is `Confined` or `Escaped`, and only the `Confined` ones have been
//! rewritten.
//!
//! Codegen dispatches on the allocation kind, never the type, so keeping `ty`
//! through the rewrite is what lets a `StackAlloc` still be typed as the heap
//! value it stands in for — downstream reads (`nonnull` metadata, field GEPs) are
//! unchanged.

mod arena;
mod collector;
#[cfg(test)]
mod conditional_tests;
mod escaping_allocations;
mod frame_confinement;
mod handover;
#[cfg(test)]
mod kept_aggregate_tests;
mod origin;
mod overwritten_fields;
mod owned_arena;
mod owned_graph;
mod owned_stack;
mod owned_util;
#[cfg(test)]
mod parked_receiver_tests;
mod promoter;
mod result_tables;
mod seal;
mod stamp;
#[cfg(test)]
mod struct_literal_tests;
#[cfg(test)]
mod tests;

use axle_hir::expr::HirExprKind;
use axle_hir::program::HirProgram;
use axle_hir::visitor::HirVisitMut;

use axle_sema_facts::ownership::retention::OwnershipFacts;

use arena::promote_arena_allocations;
use collector::{collect_escaped_block, EscapeBody};
use frame_confinement::stamp_frame_confinement;
use promoter::StackPromoter;
use result_tables::ResultTables;
use stamp::EscapeStamper;

use crate::hir_passes::memory::drop_insertion::TakenFields;

pub(in crate::hir_passes) use escaping_allocations::escaping_allocations;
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
///
/// # A handle that pays its own count
///
/// The peel describes a receiver's stake in what escapes *through* it. Each
/// classifier first asks the escaping value itself whether it needs its
/// container at all: a strong `Shared<T>` read through a pure projection
/// ([`axle_hir::expr::HirExpr::is_counted_projection`]) does not. Every place that
/// keeps one pays its own count — `refcount_balance` writes the `RefcountInc`
/// at a `return`, a field or slot store and a `let` alias, a callee keeping a
/// `Consumes` parameter at its own store, a launch raises it for the task, a
/// heap closure environment for its capture — so the container's teardown drops
/// only its own, and the container stays promotable and released.
///
/// Asked of the escaping value only, never of a receiver met while peeling: in
/// `return o.table.child` the handle is the receiver of a pointer the shared
/// object owns, which takes no count, so `o`'s count keeps the object alive and
/// `o` escapes.
pub(in crate::hir_passes) fn peel_escape_receiver(
    expr: &axle_hir::expr::HirExpr,
) -> Option<&axle_hir::expr::HirExpr> {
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
/// Run by the pass tables after the full HIR is built.
/// Splits `program` so `stdlib_handle_classes` can be borrowed
/// while function / lambda bodies are iterated mutably.
/// **Mandatory.** Stamp every allocation and closure with whether it outlives
/// the scope that made it ([`axle_hir_core::verdict::AllocEscape`]).
///
/// Runs over every body, including the ones [`promote_stack_allocations`]
/// declines to rewrite: the fact is what `drop_insertion` reads to decide who
/// owes a release, and an unanswered site leaves it choosing between a leak and
/// a double free with nothing to choose on. See [`stamp`].
///
/// The same row writes each launch's argument handover ([`handover`]): what a
/// task keeps alive past the launching statement is the other half of what
/// outlives its scope, and `drop_insertion` reads both. It also writes the
/// frame confinement of each `new T[k]` buffer ([`frame_confinement`]),
/// which `drop_insertion` and `alloc_routing` read through one classifier.
pub(crate) fn stamp_escapes(program: &mut HirProgram) {
    let facts = OwnershipFacts::build(program);
    let torn_down = program.destructor_classes();
    let results = ResultTables::of(program, &facts);
    {
        let HirProgram {
            functions,
            lambdas,
            stdlib_handle_teardowns,
            types,
            ..
        } = &mut *program;
        let calls = results.call_moves(&facts, &*stdlib_handle_teardowns);
        for function in functions.iter_mut() {
            let taken = TakenFields::of(function, types);
            let body = EscapeBody {
                block: &function.body,
                taken: &taken,
            };
            let sets = collect_escaped_block(body, calls, &torn_down);
            EscapeStamper::new(sets).visit_block(&mut function.body);
        }
        let none_taken = TakenFields::default();
        for lambda in lambdas.iter_mut() {
            let body = EscapeBody {
                block: &lambda.body,
                taken: &none_taken,
            };
            let sets = collect_escaped_block(body, calls, &torn_down);
            EscapeStamper::new(sets).visit_block(&mut lambda.body);
        }
    }
    handover::stamp_handovers(program, &facts, &torn_down, &results);
    stamp_frame_confinement(program);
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
        // Promoting a `HeapAlloc` to `StackAlloc` in a body the pass does not
        // own desyncs a decision already taken: the async body's lifetime is
        // per-suspend, the carried template's drop statements were placed
        // against the un-promoted shape. `is_rewritable_body` names the three
        // refusals.
        for function in functions.iter_mut().filter(|f| f.is_rewritable_body()) {
            StackPromoter::new(stdlib_handle_classes).visit_block(&mut function.body);
        }
        for lambda in lambdas.iter_mut() {
            StackPromoter::new(stdlib_handle_classes).visit_block(&mut lambda.body);
        }
    }

    // Between the two passes: an inlined container the stack pass just made
    // `StackAlloc` is frame-confined, so its single-write owned-heap leaf
    // children belong on the stack with it (SROA dissolves them) rather than in
    // the arena (opaque to LLVM). Rewritten to `StackAlloc`, with the container
    // recorded so `drop_insertion` elides its destructor — before the arena
    // pass, so the promoted children are invisible to the `HeapAlloc`-only
    // rewriter.
    owned_stack::promote_owned_children_to_stack(program);

    // Second pass: surviving HeapAllocs whose only escape is
    // scope-local → ArenaAlloc. Reuses the same facts, including the
    // per-class constructor ownership a `new Class(..)` allocation needs
    // (it carries no static call target to resolve through the method table).
    promote_arena_allocations(program, &facts);
}
