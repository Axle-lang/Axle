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

use axle_codegen_kernel::bounds::{GuardSplit, SplitLabels};
use axle_codegen_kernel::ir::{Cond, Int};

use super::unwind::emit_unwind_terminator;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::cache::block_cache_state::{FailureSource, SharedArm};
use crate::hir_codegen::ctx::PendingException;
use crate::hir_codegen::optimization::branch_weights::{self, BranchProfile};
use crate::hir_codegen::runtime::returned;
use crate::hir_codegen::runtime_call::RuntimeCall;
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
    let shareable = cg.frame_allows_shared_arm(set);

    if shareable {
        if let Some(arm) = cg.shared_arm_for(replay, source) {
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
    if cg.is_bare_unwind_edge(unwind_cleanups, source) {
        emit_unwind_terminator(cg)?;
        return weight_unwind_edge(cg, split);
    }
    // Take the exception into SSA *first* on both branches — `class_id`
    // (non-clearing), then `take_exception` (clearing) — so the thread-local is
    // clear before any `finally` runs; otherwise a call inside it re-observes
    // this exception via its own poll and spuriously unwinds.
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
