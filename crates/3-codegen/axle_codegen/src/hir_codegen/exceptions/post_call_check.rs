//! Post-call failure checks — what a site emits after a call that can raise.
//!
//! [`poll_raised`] is the runtime-slot probe: the question a foreign callee's
//! site asks, and the one a spawn thunk asks before it reads a value a raising
//! target left undefined. A callee that carries the failure in its own return
//! needs no probe — its site reads the tag instead — so this is the poll, not
//! the only way in.
//!
//! The cold arm a check opens is emitted once per cleanup set, not once per
//! site: [`shared_arm_for`] says when one site may branch to another's arm.

use axle_common::abi::symbol;
use axle_hir::{CleanupSetId, HirStmt, UnwindReplay};

use axle_codegen_kernel::bounds::{GuardSplit, SplitLabels};
use axle_codegen_kernel::ir::{Block, Cond, Int, Pointer};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::cache::block_cache_state::{FailureSource, SharedArm};
use crate::hir_codegen::ctx::cleanup::steps;
use crate::hir_codegen::ctx::{PendingException, TryScope};
use crate::hir_codegen::exceptions::unwind::{emit_unwind_propagation, emit_unwind_terminator};
use crate::hir_codegen::optimization::branch_weights::{self, BranchProfile};
use crate::hir_codegen::runtime::returned;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::stmt::dispatcher;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Emit the post-call failure check. Inserted by `lower_llvm_call` after every
/// user-function call whose callee can raise; on hit, either routes into the
/// current try-scope's dispatch BB (taking ptr + class_id from `source`) or
/// runs the propagation chain (cleanups, then the frame's own way out: its
/// tagged return, a return of undef after re-arming the runtime slot, or
/// `axle_unhandled_exception` for `main`).
///
/// `raised` is what the hit is: a tagged callee's site passes the `tag != 0`
/// test on the value it just received, a site calling through the runtime slot
/// passes [`poll_raised`]. `source` says where the arm finds the failure —
/// the answer to the same two transports.
///
/// `replay` is the site's own unwind edge: the owned-local releases it must
/// run, and the set they belong to.
///
/// The unwind arm is emitted only when something has to run on it; see
/// [`is_bare_unwind_edge`].
pub(in crate::hir_codegen) fn emit_post_call_unwind_check<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    replay: UnwindReplay<'_>,
    has_exc: Cond<'ctx>,
    source: FailureSource,
) -> Result<(), CodegenError> {
    // Skip the check when the current block is already terminated —
    // the call we just emitted may have been a tail-call wrapped in
    // its own terminator, in which case appending more IR here
    // would emit dead code.
    if cg.current_block_is_terminated() {
        return Ok(());
    }

    let unwind_cleanups = replay.stmts;
    let set = replay.set;
    let shareable = frame_allows_shared_arm(cg, set);

    if shareable {
        if let Some(arm) = shared_arm_for(cg, replay, source) {
            let split = cg
                .ir()
                .guard_split_reusing(has_exc, arm, labels::LL_POST_CALL_CONT)?
                .ok_or_else(|| internal_err(msg::POST_CALL_GUARD_FOLDED))?;
            return weight_unwind_edge(cg, split);
        }
    }

    // The guard skeleton is the kernel's: two blocks, the branch, and the
    // builder left inside the cold one. What stays here is the body that arm
    // runs, which is anything but one call.
    let split = cg
        .ir()
        .guard_split(
            has_exc,
            &SplitLabels {
                abort_block: labels::LL_POST_CALL_UNWIND,
                ok_block: labels::LL_POST_CALL_CONT,
            },
        )?
        .ok_or_else(|| internal_err(msg::POST_CALL_GUARD_FOLDED))?;
    // Nothing runs on this edge before the terminator, and the failure already
    // sits where this frame's caller will look: a runtime-slot failure in a
    // frame whose caller polls the slot (`main` aborts on it, another frame
    // returns undef), a recorded one in a frame that returns the tag. Taking it
    // only to put it back would be a round-trip.
    if is_bare_unwind_edge(cg, unwind_cleanups, source) {
        emit_unwind_terminator(cg)?;
        return weight_unwind_edge(cg, split);
    }
    // Take the exception into SSA *first* on both branches — `class_id`
    // (non-clearing), then `take_exception` (clearing) — so the thread-local is
    // clear before any `finally` runs; otherwise a call inside it re-observes
    // this exception via its own poll and spuriously unwinds.
    let (object, class_id) = take_failure(cg, source)?;
    let failure = PendingException {
        object,
        class_id,
        exit_release: cg.owes_nothing_selector(),
    };
    match cg.state.scopes.innermost_try() {
        Some(scope) => route_into_try_scope(cg, scope, replay, failure)?,
        None => propagate_out_of_frame(cg, unwind_cleanups, failure)?,
    }

    if shareable {
        cg.state.caches.remember_unwind_arm(
            set,
            SharedArm {
                block: split.abort(),
                cleanup_len: unwind_cleanups.len(),
                source,
            },
        );
    }
    weight_unwind_edge(cg, split)
}

/// Whether the **frame** around a site's cleanups lets its arm be shared: the
/// set must be one sema interned (a `defer` body never is) and nothing but the
/// cleanups may contribute to the arm.
///
/// With both, the arm is the take, the cleanups, the re-stash and a terminator
/// that is a constant of the function. The value operands are then sound across
/// sites: an `Alloca`-backed binding is *reloaded* inside the shared block, and
/// a `Direct` one has a single definition that dominates every site.
fn frame_allows_shared_arm(cg: &ProgramCodegen, set: CleanupSetId) -> bool {
    set.is_shared() && frame_contributes_no_cleanup(cg)
}

/// The arm an earlier site of `replay`'s set already emitted, when this site
/// may branch to it — same cleanups, and the same source to read the failure
/// from.
///
/// The cleanup count is part of the match: it is the one thing about a reused
/// arm this site can check for itself, and a list edited apart from its twins
/// shows up as a count that no longer agrees.
fn shared_arm_for<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    replay: UnwindReplay<'_>,
    source: FailureSource,
) -> Option<Block<'ctx>> {
    cg.state
        .caches
        .unwind_arm(replay.set)
        .filter(|arm| arm.cleanup_len == replay.stmts.len() && arm.source == source)
        .map(|arm| arm.block)
}

/// [`emit_post_call_unwind_check`] for a site whose callee raises through the
/// runtime slot: a runtime verb, a constructor the allocation path calls, a
/// dispatch-row body, a spawn target. None of them can carry the failure in
/// its own return, so the question is the probe.
///
/// The block is asked first because the probe is a call: this door is what a
/// site right after an arbitrary emission uses, where the previous step may
/// have sealed the block.
pub(in crate::hir_codegen) fn emit_polled_unwind_check<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    replay: UnwindReplay<'_>,
) -> Result<(), CodegenError> {
    if cg.current_block_is_terminated() {
        return Ok(());
    }
    let raised = poll_raised(cg)?;
    emit_post_call_unwind_check(cg, replay, raised, FailureSource::RuntimeSlot)
}

/// Whether an exception is armed in the thread slot — the question a site
/// whose callee raises through the runtime asks after a call, and the one a
/// spawn thunk asks before it reads a value a raising target left undefined.
///
/// `axle_has_exception` returns an `extern "C" bool`, ABI-equal to an `i8`
/// carrying a canonical 0/1. Reading it as the `i1` its row declares is sound
/// because the runtime guarantees the canonical low bit; widening that return
/// type means updating the row, or the `i1` read picks the wrong bit.
pub(in crate::hir_codegen) fn poll_raised<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
) -> Result<Cond<'ctx>, CodegenError> {
    let raised =
        RuntimeCall::new(cg, symbol::HAS_EXCEPTION).build_basic(labels::LL_HAS_EXCEPTION_CALL)?;
    Ok(Cond::assume(returned::narrow::<Int>(
        raised,
        symbol::HAS_EXCEPTION,
    )?))
}

/// Resume on the hot path and weight the branch the guard emitted.
///
/// The cold edge is tagged so LLVM's CFG layout pushes the propagation block
/// off the hot path — critical for the polling model, since without the hint
/// the branch predictor and block reordering treat the two edges as equally
/// likely. The branch is the guard's receipt: it is handed back only by the
/// resume, which is what stops a caller weighting an edge it never left.
fn weight_unwind_edge(
    cg: &mut ProgramCodegen<'_, '_>,
    split: GuardSplit<'_>,
) -> Result<(), CodegenError> {
    let branch = cg.ir().resume_after_guard(split);
    branch_weights::attach(cg.md(), branch, BranchProfile::ExceptionUnwind)
}

/// Hand the exception to the enclosing `try`'s dispatch chain — the same shape
/// a direct in-scope `throw` takes through `TryScope::receive`.
///
/// `replay.stmts` are the owned locals the `try` body declared and still holds at
/// this site. Sema bounded them at the body's first scope, so the catch keeps
/// everything declared before the `try`.
///
/// `replay.withheld` is the rest of the frame's owned locals, owed only if the
/// exception finds no handler and leaves: the site registers it and the
/// exception carries the selector that names it ([`super::exit_release`]).
fn route_into_try_scope<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    scope: TryScope<'ctx>,
    replay: UnwindReplay<'_>,
    failure: PendingException<'ctx>,
) -> Result<(), CodegenError> {
    // The `finally` of any construct abandoned between this call and the
    // target scope — a call in a catch body whose own try-scope was already
    // popped. A call in the try body is a no-op here: that finally runs
    // through the dispatch / rethrow blocks instead.
    cg.emit_finallies_above_depth(scope.finally_depth)?;
    if cg.current_block_is_terminated() {
        return Ok(());
    }
    emit_call_site_unwind_cleanups(cg, replay.stmts)?;
    if cg.current_block_is_terminated() {
        return Ok(());
    }

    // Cleanups registered *inside* the try body — above the try's snapshot
    // depth — so a polled exception bubbling up does not leak a
    // `synchronized` lock pushed within it.
    cg.emit_cleanups_above_depth(scope.cleanup_depth)?;
    // A raising call in a catch body abandons the handlers inside this try, so
    // their caught objects are released; the scope's floor keeps a handler's
    // object that the routing call is *inside* of.
    cg.emit_caught_exception_frees_above_depth(scope.caught_exception_depth)?;
    let exception = PendingException {
        exit_release: cg.register_exit_release(replay.withheld)?,
        ..failure
    };
    scope.receive(cg, exception)
}

/// No enclosing try-scope: run every active `finally` with the thread-local
/// already cleared, release the owned locals live at this call site, re-arm
/// the exception and hand it to the caller's own poll — or abort, in `main`.
fn propagate_out_of_frame<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    unwind_cleanups: &[HirStmt],
    failure: PendingException<'ctx>,
) -> Result<(), CodegenError> {
    cg.emit_finallies_above_depth(0)?;

    if !cg.current_block_is_terminated() {
        // Re-run the owned-local scope-exit cleanups sema stamped for this call:
        // this synthesised edge bypasses the statement list, so without them every
        // owned local in the frame leaks. Sound against a double free — the edge
        // propagates OUT of the frame, so the normal-path decrements never run.
        emit_call_site_unwind_cleanups(cg, unwind_cleanups)?;
    }

    if !cg.current_block_is_terminated() {
        // Re-stash into the runtime thread-local — cleared above so the
        // finallies ran clean — right before the propagation terminator hands
        // control back to the caller's poll.
        emit_unwind_propagation(cg, failure.object, failure.class_id)?;
    }
    Ok(())
}

/// `true` when the post-call unwind edge carries no code at all between its
/// entry and its terminator, so the exception can stay where the callee left
/// it.
///
/// One conjunct per thing that edge can emit, in the order it emits them:
///
/// * a try-scope on the stack routes into its dispatch chain, which consumes
///   the `(value, class_id)` pair as SSA and so needs the take;
/// * an active `finally` body is arbitrary user code, and it must not
///   re-observe the in-flight exception through its own post-call poll —
///   that is the whole reason the take happens before it;
/// * a non-empty [`steps`] runs `synchronized` unlocks,
///   owned-FFI-string frees, the caught objects of the handlers the exception
///   is leaving, or the arena rewind;
/// * a call-site unwind cleanup releases the owned locals live here;
/// * a failure sitting somewhere this frame's caller does not look has to be
///   moved first ([`failure_is_where_the_caller_looks`]).
///
/// The first three are about the frame ([`frame_contributes_no_cleanup`]), the
/// last two about the site. Any one of the five makes the take load-bearing; with
/// all five absent, the take plus its matching `__axle_throw` cancel out.
fn is_bare_unwind_edge(
    cg: &ProgramCodegen,
    unwind_cleanups: &[HirStmt],
    source: FailureSource,
) -> bool {
    frame_contributes_no_cleanup(cg)
        && unwind_cleanups.is_empty()
        && failure_is_where_the_caller_looks(cg, source)
}

/// Whether a failure found at `source` is already what this frame's caller
/// reads: the runtime slot for a frame the caller polls, the record for a frame
/// that returns the tag. The last conjunct of [`is_bare_unwind_edge`], and the
/// only one about the failure rather than the frame or the cleanup list.
fn failure_is_where_the_caller_looks(cg: &ProgramCodegen, source: FailureSource) -> bool {
    match source {
        FailureSource::RuntimeSlot => !cg.current_fn_takes_failure_slot(),
        FailureSource::Record => cg.current_fn_takes_failure_slot(),
    }
}

/// The three conjuncts of [`is_bare_unwind_edge`] that are about the **frame**
/// rather than about the site's own cleanup list: no enclosing `try`, no active
/// `finally`, an empty [`steps`] chain.
///
/// Read by [`is_bare_unwind_edge`] and by [`frame_allows_shared_arm`], and it is one
/// function for the reason the two asks agree: both answer "is there anything
/// here besides the cleanups". A further contributor written into one caller and
/// not the other is a site sharing an arm built without it — a `synchronized`
/// unlock, say, emitted by the arm of a `synchronized`-free site.
fn frame_contributes_no_cleanup(cg: &ProgramCodegen) -> bool {
    !cg.state.scopes.has_open_try() && cg.current_finally_depth() == 0 && steps::is_empty(cg)
}

/// The pending failure as SSA values, from wherever `source` keeps it.
///
/// A record is read in place: the runtime slot was never armed on that path, so
/// there is nothing to clear before a `finally` runs.
fn take_failure<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    source: FailureSource,
) -> Result<(Pointer<'ctx>, Int<'ctx>), CodegenError> {
    match source {
        FailureSource::RuntimeSlot => take_exception_into_ssa(cg),
        FailureSource::Record => {
            let record = cg.failure_record()?;
            cg.read_failure_record(record)
        }
    }
}

/// Take the pending exception out of the runtime thread-local into SSA
/// values: read `CURRENT_EXCEPTION_CLASS_ID` (non-clearing) then
/// `TAKE_EXCEPTION` (clears both runtime slots). After this call the
/// thread-local is empty, so any `finally` body lowered next cannot
/// re-observe the in-flight exception through its own post-call poll.
/// The returned `(ptr, class_id)` carry the exception for the dispatch
/// chain or a re-stash before frame-by-frame propagation.
pub(super) fn take_exception_into_ssa<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
) -> Result<(Pointer<'ctx>, Int<'ctx>), CodegenError> {
    let class_id = RuntimeCall::new(cg, symbol::CURRENT_EXCEPTION_CLASS_ID)
        .build_basic(labels::LL_CLASS_ID_LOAD_CALL)?;
    let class_val = returned::narrow::<Int>(class_id, symbol::CURRENT_EXCEPTION_CLASS_ID)?;
    let taken =
        RuntimeCall::new(cg, symbol::TAKE_EXCEPTION).build_basic(labels::LL_TAKE_EXCEPTION_CALL)?;
    let ptr_val = returned::narrow::<Pointer>(taken, symbol::TAKE_EXCEPTION)?;
    Ok((ptr_val, class_val))
}

/// Re-emit the owned-local scope-exit cleanups sema stamped for the
/// throwing site, in LIFO drop order, on the post-call unwind edge. An
/// empty list (nothing owned at that point) is a no-op.
pub(super) fn emit_call_site_unwind_cleanups(
    cg: &mut ProgramCodegen,
    stmts: &[HirStmt],
) -> Result<(), CodegenError> {
    for stmt in stmts {
        dispatcher::lower(cg, stmt)?;
        if cg.current_block_is_terminated() {
            break;
        }
    }
    Ok(())
}
