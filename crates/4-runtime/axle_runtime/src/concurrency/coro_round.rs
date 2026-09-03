//! The coroutine resume round — the loop's other engine half, split from
//! [`crate::coro_scheduler`] along the "IO reactor vs coroutine driver"
//! seam. Resumes every registered, non-running coroutine in drained
//! batches, settling each batch's outcomes under one task-table lock, and
//! reuses the scheduler's [`advance_io_round`] and [`capture_pending`]
//! settle helpers so the two halves cannot diverge.

use axle_common::abi::ASYNC_STATE_DONE;

use crate::coro::types::ResultDrop;
use crate::coro::StashedException;
use crate::coro_scheduler::{advance_io_round, capture_pending};
use crate::spawn_args::teardown_coro_frame;
use crate::task_table::RunnableCoro;
use crate::thread::{file_into_tasks, with_tasks, TaskEntry};

/// One resumed coroutine's settlement, computed lock-free during the resume
/// loop and applied to the task table once the whole pass is drained. The
/// two `run_one_round` completion paths (raised exception, `ASYNC_STATE_DONE`)
/// collapse to the same `Done` shape; the not-yet-finished path carries only
/// the dependency the re-entry guard recorded.
enum ResumeOutcome {
    /// The machine finished — its frame has already been torn down here
    /// (before the settle phase), so only the table update remains.
    Done {
        result: i64,
        exception: Option<StashedException>,
        result_drop: ResultDrop,
    },
    /// The machine yielded without finishing: `park_dep` is the dependency
    /// the re-entry guard found pending (`0` = none, stays runnable).
    Yielded { park_dep: i64 },
}

/// Resume every registered, non-running coroutine, draining chained
/// wakeups within the round. Returns `true` when anything completed or
/// advanced its state word — the loop's progress signal.
///
/// The inner `loop` is the eager-IO short-circuit: a machine that
/// transitions state without parking (`park_dep == 0` → `mark_runnable`)
/// is re-queued immediately and picked up in the next pass, folding
/// what would be N separate outer `run_one_round` calls (one per await
/// for instantly-resolved IO) into a single call with N inner passes.
///
/// A pass that advances **nothing** ends the round even if the queue is
/// non-empty: a machine blocked on a not-yet-ready *passive* dependency
/// (timer / thread / offload) stays runnable by design (no mutation will
/// wake it), so draining "until empty" would busy-spin until the timer
/// fires — never yielding to the caller's deadline check or to
/// `park_idle`. Deferring those no-progress machines to the next round
/// lets the driver sleep to the nearest deadline instead. E0721 (no await
/// in loops) bounds genuine state-machine progress, so a productive pass
/// always terminates.
///
/// Each pass resumes its whole drained batch lock-free (a resume may itself
/// lock the table — `axle_future_is_done` — so no lock can be held across
/// it), collecting one [`ResumeOutcome`] per coroutine, then settles all of
/// them under a single acquisition — the pass's one table round-trip,
/// mirroring [`advance_io_round`]'s attempt-then-reinsert shape. A same-pass
/// awaiter of a coroutine that completes earlier in the same batch observes
/// it as not-yet-done (the completion settles after the whole batch is
/// resumed) and parks; `pass_progressed` is still `true` from the completion,
/// so the drain-until-stable loop immediately runs another pass in which the
/// awaiter observes the now-settled `Done` and proceeds — the same eager
/// short-circuit the fn doc above describes, one pass wider.
pub(crate) fn run_one_round() -> bool {
    let mut progressed = advance_io_round();
    loop {
        // Nothing runnable is what a thread with no table has, so the round
        // ends here rather than spinning.
        let runnable = with_tasks(|t| t.take_runnable_tasks()).unwrap_or_default();
        if runnable.is_empty() {
            break;
        }
        let mut pass_progressed = false;
        let mut outcomes: Vec<(i64, ResumeOutcome)> = Vec::with_capacity(runnable.len());
        for coro in runnable {
            let RunnableCoro {
                id,
                resume,
                frame,
                frame_size,
                owned_str_offsets,
                owned_str_count,
                result_drop,
            } = coro;
            // SAFETY: word 0 of a live frame is the `__state` i64 — the
            // layout contract every resume function upholds.
            let state_before = unsafe { *(frame as *const i64) };
            // Mark which machine is resuming + clear the park slot, so a
            // `false` re-entry guard inside `resume` records its dependency
            // (see `axle_future_is_done`). SAVE the enclosing values first:
            // an inline await (a ternary / match / `.timeout` arm that codegen
            // drives in place) re-enters `run_one_round` from inside this very
            // `resume`, so restoring — not zeroing — is what keeps the OUTER
            // machine's `RESUMING`/`PARK_DEP` intact once the nested drive
            // returns. Zeroing them stranded the outer coroutine as a plain
            // runnable instead of a precise waiter → busy-poll.
            let prev_resuming = crate::coro::RESUMING.with(|r| r.get());
            let prev_park_dep = crate::coro::PARK_DEP.with(|d| d.get());
            crate::coro::RESUMING.with(|r| r.set(id));
            crate::coro::PARK_DEP.with(|d| d.set(0));
            // A resume function is codegen'd to `raise`, never to unwind; a
            // panic escaping one would cross the `extern "C"` await boundary
            // (UB). Arm the exception slot instead, so the `capture_pending`
            // below turns it into the machine's terminal throw — the awaiter
            // gets a diagnosable exception and the loop keeps running, exactly
            // as the offload worker funnels a job panic.
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| resume(frame)))
                .unwrap_or_else(|_| {
                    crate::marshal::raise(
                        axle_common::lang::exception_name::ILLEGAL_STATE,
                        "async coroutine resume panicked",
                    );
                    0
                });
            let park_dep = crate::coro::PARK_DEP.with(|d| d.get());
            crate::coro::RESUMING.with(|r| r.set(prev_resuming));
            crate::coro::PARK_DEP.with(|d| d.set(prev_park_dep));
            // A raise left in the slot becomes the machine's terminal
            // outcome — captured as an owned exception (native messages
            // snapshotted) so a later throw can't corrupt it.
            if let Some(exc) = capture_pending() {
                // SAFETY: the frame came from `axle_spawn_args_alloc`; the
                // table still marks `id` as running (`take_runnable_tasks`
                // set it, the settle phase below clears it), and both
                // `axle_future_cancel` and a fresh `take_runnable_tasks`
                // pass skip a running entry — so nothing else can touch this
                // frame before it is torn down here.
                unsafe {
                    teardown_coro_frame(frame, frame_size, owned_str_offsets, owned_str_count)
                };
                // Exception path: no valued result, so nothing owned to free.
                outcomes.push((
                    id,
                    ResumeOutcome::Done {
                        result: 0,
                        exception: Some(exc),
                        result_drop: ResultDrop::None,
                    },
                ));
                progressed = true;
                pass_progressed = true;
                continue;
            }
            // SAFETY: same word-0 contract as above.
            let state_after = unsafe { *(frame as *const i64) };
            if state_after == ASYNC_STATE_DONE {
                // SAFETY: the frame is torn down exactly once — same running-flag
                // guard as the exception path above.
                unsafe {
                    teardown_coro_frame(frame, frame_size, owned_str_offsets, owned_str_count)
                };
                outcomes.push((
                    id,
                    ResumeOutcome::Done {
                        result: r,
                        exception: None,
                        result_drop,
                    },
                ));
                progressed = true;
                pass_progressed = true;
            } else {
                outcomes.push((id, ResumeOutcome::Yielded { park_dep }));
                if state_after != state_before {
                    progressed = true;
                    pass_progressed = true;
                }
            }
        }
        // Settle the whole batch in one lock acquisition. Order matches the
        // resume order above, so a completion settled here is visible to any
        // *later* pass's dependency check exactly as before — only a
        // same-pass awaiter processed earlier sees the deferred completion,
        // handled by the extra pass described in the fn doc.
        file_into_tasks(|table| {
            for (id, outcome) in outcomes {
                match outcome {
                    ResumeOutcome::Done {
                        result,
                        exception,
                        result_drop,
                    } => {
                        table.insert_done(id, result, exception, result_drop);
                    }
                    ResumeOutcome::Yielded { park_dep } => {
                        // Park on the dependency the re-entry guard found pending,
                        // or re-queue as runnable when the machine advanced.
                        let blocked_on = if park_dep != 0 {
                            table.park(id, park_dep)
                        } else {
                            table.mark_runnable(id);
                            None
                        };
                        if let Some(TaskEntry::Coro(c)) = table.get_mut(&id) {
                            c.running = false;
                            c.blocked_on = blocked_on;
                        }
                    }
                }
            }
        });
        // A full pass that advanced nothing means the remaining runnable
        // machines are all re-checking unready passive deps — defer them to
        // the next round so the caller can sleep to a deadline instead of
        // spinning (see the fn doc).
        if !pass_progressed {
            break;
        }
    } // end drain-until-stable loop
    progressed
}
