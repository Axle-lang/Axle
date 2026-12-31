//! Escape analysis + stack promotion.
//!
//! Two passes, each over the `OwnershipFacts` of the program it receives, plus the
//! arena and owned-child sub-passes. [`collector::collect_escaped_block`] is a
//! read-only `HirVisit` walk that stamps `AllocEscape` on every `HeapAlloc` in a
//! position forcing it to outlive its scope; [`promoter::StackPromoter`] is the
//! `HirVisitMut` rewrite that turns each `Confined` one into `StackAlloc`, keeping
//! its `ty` — codegen dispatches on kind, not type, so the type is untouched.
//!
//! # The contract the argument rule rests on
//!
//! An allocation passed as a call or constructor argument stays promotable
//! unless the callee keeps it — the retention facts answer `own`, a machine
//! frame, or a body that parks the value past the call. The machine frame is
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
#[cfg(test)]
mod closure_tests;
mod collector;
#[cfg(test)]
mod conditional_tests;
#[cfg(test)]
mod dropped_place_tests;
mod escaping_allocations;
mod frame_confinement;
mod handover;
#[cfg(test)]
mod kept_aggregate_tests;
#[cfg(test)]
mod number_read_tests;
mod one_tier;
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

use axle_hir::program::HirProgram;
use axle_hir::visitor::HirVisitMut;

use axle_sema_facts::ownership::retention::OwnershipFacts;

use arena::promote_arena_allocations;
use collector::{collect_escaped_block, EscapeBody};
use frame_confinement::stamp_frame_confinement;
use promoter::{LastingBindings, StackPromoter};
use result_tables::ResultTables;
use stamp::EscapeStamper;

use crate::hir_passes::memory::drop_insertion::TakenFields;

pub(in crate::hir_passes) use escaping_allocations::escaping_allocations;
/// The `let`-init origin map both escape walkers key their reassignment
/// reconciliation on, re-exported for the passes downstream of this one.
pub(in crate::hir_passes) use origin::{OriginMap, OriginVariants};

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
            stdlib_handle_teardowns,
            types,
            ..
        } = &mut *program;
        let calls = results.call_moves(&facts, &*stdlib_handle_teardowns);
        let callees = results.callee_returns(&facts);
        for function in functions.iter_mut() {
            let taken = TakenFields::of(function, types);
            let body = EscapeBody {
                block: &function.body,
                taken: &taken,
            };
            let sets = collect_escaped_block(body, calls, &torn_down);
            let beside =
                one_tier::objects_beside_one_made_elsewhere(&function.body, callees, &torn_down);
            EscapeStamper::new(sets, beside).visit_block(&mut function.body);
        }
    }
    handover::stamp_handovers(program, &facts, &torn_down, &results);
    stamp_frame_confinement(program, &facts);
}

/// Rewrite each `HeapAlloc` that does not outlive its frame to a `StackAlloc`, then
/// what only escapes its scope to an `ArenaAlloc`. Reads what [`stamp_escapes`] wrote.
pub(crate) fn promote_stack_allocations(program: &mut HirProgram) {
    let facts = OwnershipFacts::build(program);

    {
        let HirProgram {
            functions,
            stdlib_handle_classes,
            ..
        } = &mut *program;
        // Promoting a `HeapAlloc` to `StackAlloc` in a body the pass does not
        // own desyncs a decision already taken: the machine's lifetime is
        // per-suspend, the carried template's drop statements were placed
        // against the un-promoted shape. `is_rewritable_body` names the three
        // refusals.
        for function in functions.iter_mut().filter(|f| f.is_rewritable_body()) {
            let lasting = LastingBindings::of(function);
            StackPromoter::new(stdlib_handle_classes, lasting).visit_block(&mut function.body);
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
