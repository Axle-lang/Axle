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
use axle_hir::UnwindReplay;

use axle_codegen_llvm_kernel::bounds::{GuardSplit, SplitLabels};
use axle_codegen_llvm_kernel::ir::{Cond, Int};

use super::unwind::emit_unwind_terminator;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::abandoned::AbandonedBlock;
use crate::hir_codegen::ctx::cache::block_cache_state::{FailureSource, SharedArm};
use crate::hir_codegen::ctx::PendingException;
use crate::hir_codegen::optimization::branch_weights::{self, BranchProfile};
use crate::hir_codegen::runtime::returned;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// What a post-call check tests, and where its arm finds the failure when the
/// test holds.
pub(in crate::hir_codegen) struct RaisedFailure<'ctx> {
    /// The condition that says the callee raised.
    pub raised: Cond<'ctx>,
    /// The transport carrying the failure.
    pub source: FailureSource,
}

/// Emits the failure check after a call whose callee can raise. On a hit it
/// routes into the current try-scope's dispatch block (taking the pointer and
/// class id from `source`) or runs the propagation chain: the cleanups, then the
/// frame's own way out (its tagged return, a return of undef after re-arming the
/// runtime slot, or `axle_unhandled_exception` for `main`).
///
/// `raised` is what the hit is: a tagged callee's site passes the `tag != 0`
/// test, a site calling through the runtime slot passes [`poll_raised`].
/// `source` says where the arm finds the failure on the same two transports.
///
/// `replay` is the site's own unwind edge: the owned-local releases it must
/// run, and the set they belong to.
///
/// The unwind arm is emitted only when something has to run on it; see
/// [`is_bare_unwind_edge`].
pub(in crate::hir_codegen) fn emit_post_call_unwind_check<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    replay: UnwindReplay<'_>,
    failure: RaisedFailure<'ctx>,
) -> Result<(), CodegenError> {
    branch_on_failure(cg, replay, failure, None)
}

/// The check behind [`emit_post_call_unwind_check`], for a site that may also
/// owe the release of a block nothing else names.
///
/// `abandoned_block` is the storage an allocation obtained before its
/// constructor ran. On the unwind arm it is released **before** the replayed
/// cleanups, since no local holds it and no statement of the replay can reach
/// it, and by the release its owner names. Its address is a value of this site,
/// so the arm is never shared with a twin of the same cleanup set.
fn branch_on_failure<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    replay: UnwindReplay<'_>,
    failure: RaisedFailure<'ctx>,
    abandoned_block: Option<AbandonedBlock<'ctx>>,
) -> Result<(), CodegenError> {
    let RaisedFailure {
        raised: has_exc,
        source,
    } = failure;
    // The call just emitted may have been a tail call wrapped in its own
    // terminator; more IR here would be dead code.
    if cg.current_block_is_terminated() {
        return Ok(());
    }

    let unwind_cleanups = replay.stmts;
    let set = replay.set;
    let shareable = abandoned_block.is_none() && cg.frame_allows_shared_arm(set);

    if shareable {
        if let Some(arm) = cg.shared_arm_for(replay, source) {
            let split = cg
                .ir()
                .guard_split_reusing(has_exc, arm, labels::LL_POST_CALL_CONT)?
                .ok_or_else(|| internal_err(msg::POST_CALL_GUARD_FOLDED))?;
            return weight_unwind_edge(cg, split);
        }
    }

    // The kernel owns the guard skeleton (two blocks, the branch, the builder
    // left in the cold one); the arm's body is this module's.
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
    // The release does not touch the failure slot, so it may precede the take.
    if let Some(block) = abandoned_block {
        block.release(cg)?;
    }
    // Nothing else runs on this edge and the failure already sits where this
    // frame's caller looks; taking it only to put it back would be a round-trip.
    if cg.is_bare_unwind_edge(unwind_cleanups, source) {
        emit_unwind_terminator(cg)?;
        return weight_unwind_edge(cg, split);
    }
    // Taken into SSA *first* on both branches so the thread-local is clear before
    // any `finally` runs; otherwise a call inside it re-observes this exception
    // through its own poll and spuriously unwinds.
    let (object, class_id) = cg.take_failure(source)?;
    let failure = PendingException {
        object,
        class_id,
        exit_release: cg.owes_nothing_selector(),
    };
    match cg.state.scopes.innermost_try() {
        Some(scope) => cg.route_into_try_scope(scope, replay, failure)?,
        None => cg.propagate_out_of_frame(unwind_cleanups, failure)?,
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

/// [`emit_post_call_unwind_check`] for a site whose callee raises through the
/// runtime slot: a runtime verb, a constructor the allocation path calls, a
/// dispatch-row body, a spawn target. None can carry the failure in its own
/// return, so the check is the probe.
///
/// The terminated-block test comes first because the probe is a call, and a site
/// right after an arbitrary emission may find the block sealed.
pub(in crate::hir_codegen) fn emit_polled_unwind_check<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    replay: UnwindReplay<'_>,
) -> Result<(), CodegenError> {
    poll_then_branch_on_failure(cg, replay, None)
}

/// [`emit_polled_unwind_check`] for a constructor call over a block the
/// allocation just obtained: on the unwind arm the block is released through
/// [`AbandonedBlock::release`], whichever tier it came from, then the cleanups
/// run. The object is not constructed, so no destructor runs, and the fields the
/// constructor already wrote are not released.
pub(in crate::hir_codegen) fn emit_polled_unwind_check_abandoning<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    replay: UnwindReplay<'_>,
    abandoned_block: AbandonedBlock<'ctx>,
) -> Result<(), CodegenError> {
    poll_then_branch_on_failure(cg, replay, Some(abandoned_block))
}

fn poll_then_branch_on_failure<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    replay: UnwindReplay<'_>,
    abandoned_block: Option<AbandonedBlock<'ctx>>,
) -> Result<(), CodegenError> {
    if cg.current_block_is_terminated() {
        return Ok(());
    }
    let raised = poll_raised(cg)?;
    let failure = RaisedFailure {
        raised,
        source: FailureSource::RuntimeSlot,
    };
    branch_on_failure(cg, replay, failure, abandoned_block)
}

/// Whether an exception is armed in the thread slot: asked after a runtime-slot
/// call, and by a spawn thunk before it reads a value a raising target left
/// undefined.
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

/// Resumes on the hot path and weights the branch the guard emitted.
///
/// The cold edge is tagged so LLVM's layout pushes the propagation block off the
/// hot path; without the hint every call site of the polling model treats the
/// two edges as equally likely. The branch is the guard's receipt, handed back
/// only by the resume, so a caller cannot weight an edge it never left.
fn weight_unwind_edge(
    cg: &mut ProgramCodegen<'_, '_>,
    split: GuardSplit<'_>,
) -> Result<(), CodegenError> {
    let branch = cg.ir().resume_after_guard(split);
    branch_weights::attach(cg.md(), branch, BranchProfile::ExceptionUnwind)
}
