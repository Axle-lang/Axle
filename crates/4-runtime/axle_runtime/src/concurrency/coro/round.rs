//! The coroutine resume round — the coroutine-driver half of the loop, beside
//! [`crate::coro_scheduler`]'s IO reactor half. Resumes every registered,
//! non-running coroutine in drained batches, settling each batch under one
//! table borrow, through the scheduler's [`advance_io_round`] and
//! [`capture_pending`] so the two halves cannot diverge.

use axle_common::abi::ASYNC_STATE_DONE;

use crate::coro::types::ResultDrop;
use crate::coro::{self, CoroTask, StashedException};
use crate::coro_scheduler::{advance_io_round, capture_pending};
use crate::os_time::Monotonic;
use crate::resume_cells::CANCEL_REQUESTS;
use crate::spawn_args::teardown_coro_frame;
use crate::task_table::{RunnableCoro, TaskEntry};
use crate::thread::{file_into_tasks, with_tasks};

/// One resumed coroutine's settlement, computed with the table released
/// during the resume loop and applied once the whole pass is drained. The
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
    /// A sibling cancelled this machine earlier in the batch, before the round
    /// reached it: it was never resumed, and its frame is still whole in its row.
    Cancelled,
    /// The machine yielded without finishing: `park_dep` is the dependency
    /// the re-entry guard found pending (`0` = none, stays runnable).
    Yielded { park_dep: i64 },
}

/// Resume every registered, non-running coroutine, draining chained
/// wakeups within the round. Returns `true` when anything completed or
/// advanced its state word — the loop's progress signal.
///
/// The inner `loop` is the eager-IO short-circuit: a machine that advances
/// without parking is re-queued and taken by the next pass, folding N
/// instantly-resolved awaits into one call.
///
/// A pass that advances **nothing** ends the round even with machines still
/// runnable: one blocked on a passive dependency (timer / thread / offload)
/// stays runnable by design, and draining until empty would spin instead of
/// letting the driver sleep to the nearest deadline. E0721 (no await in loops)
/// bounds genuine progress, so a productive pass always terminates.
///
/// Each pass resumes its batch with the table released (a resume re-enters it
/// through `axle_coro_is_done`), then settles every outcome under one borrow.
/// A same-pass awaiter of an earlier completion sees it not yet done and
/// parks; the completion's progress runs one more pass, where it proceeds.
pub(crate) fn run_one_round() -> bool {
    let mut progressed = advance_io_round() | wake_parked_tasks();
    loop {
        // Nothing runnable is what a thread with no table has, so the round
        // ends here rather than spinning.
        let runnable = with_tasks(|t| t.take_runnable_tasks()).unwrap_or_default();
        if runnable.is_empty() {
            break;
        }
        let mut pass_progressed = false;
        let mut outcomes: Vec<(i64, ResumeOutcome)> = Vec::with_capacity(runnable.len());
        // A cancel that lands on a coroutine of this batch changes the counter;
        // from then on every member is asked whether it carries a request.
        let cancels_at_start = CANCEL_REQUESTS.with(|n| n.get());
        let mut cancel_pass = false;
        for coro in runnable {
            let RunnableCoro {
                id,
                resume,
                frame,
                frame_size,
                frame_drops,
                frame_drop_count,
                result_drop,
            } = coro;
            cancel_pass |= CANCEL_REQUESTS.with(|n| n.get()) != cancels_at_start;
            if cancel_pass && carries_cancel_request(id) {
                outcomes.push((id, ResumeOutcome::Cancelled));
                progressed = true;
                pass_progressed = true;
                continue;
            }
            // SAFETY: word 0 of a live frame is the `__state` i64 — the
            // layout contract every resume function upholds.
            let state_before = unsafe { *(frame as *const i64) };
            // Saved and restored, not zeroed: an inline await re-enters this
            // round from inside `resume`, and the outer machine must keep its
            // `RESUMING` / `PARK_DEP` or it busy-polls as a plain runnable.
            let prev_resuming = coro::RESUMING.with(|r| r.get());
            let prev_park_dep = coro::PARK_DEP.with(|d| d.get());
            coro::RESUMING.with(|r| r.set(id));
            coro::PARK_DEP.with(|d| d.set(0));
            // A resume function raises through the exception slot and never
            // unwinds: codegen emits no landing pad, and an `extern "C"`
            // function that panicked aborts at its own boundary.
            let r = resume(frame);
            let park_dep = coro::PARK_DEP.with(|d| d.get());
            coro::RESUMING.with(|r| r.set(prev_resuming));
            coro::PARK_DEP.with(|d| d.set(prev_park_dep));
            // Captured as an owned exception so a later throw on this thread
            // cannot corrupt it.
            if let Some(exc) = capture_pending() {
                // SAFETY: the frame came from `axle_spawn_args_alloc`; the
                // table still marks `id` as running (`take_runnable_tasks`
                // set it, the settle phase below clears it), and both
                // `axle_coro_cancel` and a fresh `take_runnable_tasks`
                // pass skip a running entry — so nothing else can touch this
                // frame before it is torn down here.
                unsafe { teardown_coro_frame(frame, frame_size, frame_drops, frame_drop_count) };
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
                unsafe { teardown_coro_frame(frame, frame_size, frame_drops, frame_drop_count) };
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
        cancel_pass |= CANCEL_REQUESTS.with(|n| n.get()) != cancels_at_start;
        let mut cancelled: Vec<CancelledRelease> = Vec::new();
        file_into_tasks(|table| {
            for (id, outcome) in outcomes {
                // A row marked by a cancel that arrived while the round held it
                // leaves the table instead of being filed: what it would have
                // become has no awaiter any more.
                if cancel_pass
                    && matches!(table.get(&id), Some(TaskEntry::Coro(c)) if c.cancel_requested)
                {
                    // The check above matched this row as a coroutine's.
                    let Some(TaskEntry::Coro(task)) = table.remove(&id) else {
                        continue;
                    };
                    cancelled.push(CancelledRelease::of(task, outcome));
                    continue;
                }
                match outcome {
                    ResumeOutcome::Done {
                        result,
                        exception,
                        result_drop,
                    } => {
                        table.insert_done(id, result, exception, result_drop);
                    }
                    // Skipped only for a request, which the check above has
                    // already taken off the table.
                    ResumeOutcome::Cancelled => {}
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
        // A removed row woke its waiters, which are runnable now: the pass
        // advanced even if no state word changed.
        progressed |= !cancelled.is_empty();
        // Released with the table let go: a destructor may enter the runtime.
        for gone in cancelled {
            gone.release();
        }
        if !pass_progressed {
            break;
        }
    }
    progressed
}

/// Whether the row of coroutine `id` carries a cancel that arrived while the
/// round held it.
fn carries_cancel_request(id: i64) -> bool {
    with_tasks(|t| matches!(t.get(&id), Some(TaskEntry::Coro(c)) if c.cancel_requested))
        .unwrap_or(false)
}

/// What a cancelled machine still owns, to be released once the table is let go.
enum CancelledRelease {
    /// Its frame is whole: it yielded, or it was never resumed.
    Frame {
        frame: *mut u8,
        frame_size: i64,
        frame_drops: *const u8,
        frame_drop_count: i64,
    },
    /// It finished in the resume that took the request: the frame is already
    /// torn down, and the result and the throw it captured have no awaiter.
    Finished {
        result: i64,
        exception: Option<StashedException>,
        result_drop: ResultDrop,
    },
}

impl CancelledRelease {
    /// What the round was about to file for `outcome`, given the coroutine's
    /// removed row `task`.
    fn of(task: CoroTask, outcome: ResumeOutcome) -> Self {
        match outcome {
            ResumeOutcome::Done {
                result,
                exception,
                result_drop,
            } => Self::Finished {
                result,
                exception,
                result_drop,
            },
            // Yielded or never resumed: the row still owns the whole frame.
            ResumeOutcome::Yielded { .. } | ResumeOutcome::Cancelled => Self::Frame {
                frame: task.frame,
                frame_size: task.frame_size,
                frame_drops: task.frame_drops,
                frame_drop_count: task.frame_drop_count,
            },
        }
    }

    fn release(self) {
        match self {
            Self::Frame {
                frame,
                frame_size,
                frame_drops,
                frame_drop_count,
            } => {
                // SAFETY: the row left the table (or was never resumed), so this
                // is the frame's only holder, torn down exactly once.
                unsafe { teardown_coro_frame(frame, frame_size, frame_drops, frame_drop_count) };
            }
            Self::Finished {
                result,
                exception,
                result_drop,
            } => {
                // SAFETY: the row left the table, so nothing awaits `result`
                // and this is the only release it will see.
                unsafe { result_drop.release(result) };
                if let Some(exception) = exception {
                    // SAFETY: the capture is not re-stashed; this is its sole owner.
                    unsafe { exception.discard() };
                }
            }
        }
    }
}

/// Wake the stackful tasks a timer, a deadline or a finished offload or thread
/// now owes a look, and release what abandoned tasks left behind. `true` when a
/// task was made runnable.
///
/// Part of the coroutine round because timers are this engine's rows, and so
/// that the task half of the same step runs what it woke. The release runs with
/// the table let go: a result's destructor may enter the runtime.
///
/// The clock is read only when some task is owed a wake: most rounds owe none,
/// and the table borrow the round already takes answers that for free.
fn wake_parked_tasks() -> bool {
    let (woke, released) = with_tasks(|t| {
        let woke = t.owes_wakes() && t.wake_due(Monotonic::now());
        (woke, t.take_released_later())
    })
    .unwrap_or_default();
    for outcome in released {
        // SAFETY: each outcome left the table when `take_released_later`
        // drained it, and the borrow has ended.
        unsafe { outcome.release() };
    }
    woke
}
