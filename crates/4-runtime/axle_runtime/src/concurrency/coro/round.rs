//! The coroutine resume round — the coroutine-driver half of the loop, beside
//! [`crate::coro_scheduler`]'s IO reactor half. Resumes every registered,
//! non-running coroutine in drained batches, settling each batch under one
//! table borrow, through the scheduler's [`advance_io_round`] and
//! [`capture_pending`] so the two halves cannot diverge.

use core::mem;

use axle_common::abi::ASYNC_STATE_DONE;

use crate::coro::types::{Listing, OwedWake, ResultDrop};
use crate::coro::{self, CoroTask, StashedException};
use crate::coro_scheduler::{advance_io_round, capture_pending};
use crate::inbox;
use crate::os_time::Monotonic;
use crate::resume_cells::{CANCEL_REQUESTS, NO_DEPENDENCY, PARKED_ON_WAIT_LIST};
use crate::spawn_args::teardown_coro_frame;
use crate::task_table::{RunnableCoro, TaskEntry, TaskTable};
use crate::thread::{file_into_tasks, release_abandoned, with_tasks};
use crate::wait;

/// One resumed coroutine's settlement, computed with the table released
/// during the resume loop and applied once the whole pass is drained. Both
/// completion paths (raised exception, `ASYNC_STATE_DONE`) collapse to the same
/// `Done` shape; the not-yet-finished path carries only the dependency the
/// re-entry guard recorded.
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
    Yielded { park_dep: i64, state: StateWord },
}

/// Whether a yielded machine's state word moved across its resume.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StateWord {
    Advanced,
    Unchanged,
}

impl ResumeOutcome {
    /// Whether a cancel that reached machine `id` while the round held it must
    /// give it up rather than stop it: it yielded parked on a wait list or
    /// holding a primitive, or — never resumed in this pass — its row says it
    /// may be registered on one. A finished machine owns nothing a teardown
    /// would lose.
    fn cannot_be_stopped(&self, table: &TaskTable, id: i64) -> bool {
        match self {
            Self::Done { .. } => false,
            Self::Yielded { park_dep, .. } => {
                *park_dep == PARKED_ON_WAIT_LIST || wait::coroutine_holds_a_primitive(id)
            }
            Self::Cancelled => table.cannot_be_stopped(id),
        }
    }

    /// Drop the holds count of a machine that finished, whichever way its row
    /// is then filed or torn down ([`wait::forget_coroutine_holds`]).
    fn forget_holds_once_finished(&self, id: i64) {
        match self {
            Self::Done { .. } => wait::forget_coroutine_holds(id),
            Self::Yielded { .. } | Self::Cancelled => {}
        }
    }

    /// Whether the resume counts toward the round's progress signal.
    fn made_progress(&self) -> bool {
        match self {
            Self::Done { .. } | Self::Cancelled => true,
            Self::Yielded { state, .. } => *state == StateWord::Advanced,
        }
    }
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
/// runnable: a machine woken to look at an answer that has not moved — a
/// spurious wake, a wake owed while it ran — yields unchanged, and draining
/// until empty would spin instead of letting the driver sleep to the nearest
/// deadline. E0721 (no await in loops) bounds genuine progress, so a
/// productive pass always terminates.
///
/// Each pass resumes its batch with the table released (a resume re-enters it
/// through `axle_coro_is_done`), then settles every outcome under one borrow.
/// A same-pass awaiter of an earlier completion sees it not yet done and
/// parks; the completion's progress runs one more pass, where it proceeds.
pub(crate) fn run_one_round() -> bool {
    let mut progressed = advance_io_round() | wake_parked_tasks();
    // One batch per round, refilled by every pass: the table drains into it
    // instead of handing back a fresh `Vec`. A local rather than a
    // thread-local, so a resume that re-enters the round — an inline await
    // driving the carrier — works on a stack frame of its own with an empty
    // batch and can never alias the one this pass is iterating.
    let mut batch: Vec<RunnableCoro> = Vec::new();
    loop {
        // Nothing runnable is what a thread with no table has, so the round
        // ends here rather than spinning.
        with_tasks(|table| table.take_runnable_tasks(&mut batch));
        if batch.is_empty() {
            break;
        }
        // A cancel that lands on a coroutine of this batch changes the counter;
        // from then on every member is asked whether it carries a request.
        let cancels_at_start = CANCEL_REQUESTS.with(|n| n.get());
        let mut cancel_pass = false;
        let mut outcomes: Vec<(i64, ResumeOutcome)> = Vec::with_capacity(batch.len());
        for coro in batch.drain(..) {
            cancel_pass |= CANCEL_REQUESTS.with(|n| n.get()) != cancels_at_start;
            let id = coro.id;
            let outcome = if cancel_pass && carries_cancel_request(id) {
                ResumeOutcome::Cancelled
            } else {
                resume_one(coro)
            };
            outcomes.push((id, outcome));
        }
        cancel_pass |= CANCEL_REQUESTS.with(|n| n.get()) != cancels_at_start;
        let pass_progressed = outcomes.iter().any(|(_, outcome)| outcome.made_progress());
        let cancelled = settle_pass(outcomes, CancelCheck::when_observed(cancel_pass));
        // A removed row woke its waiters, which are runnable now: the pass
        // advanced even if no state word changed.
        progressed |= pass_progressed || !cancelled.is_empty();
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

/// Run the first segment of the coroutine `id` now, on the caller's stack, up to
/// its first wait, and file the outcome under its handle: a result, a captured
/// exception, or a machine parked on what it waits for.
///
/// The call site of an `async fn` goes through here, so the body's statements
/// before its first wait run at the call, in the caller's order. A row that is
/// not a coroutine, or is already running, is left as it is.
pub(crate) fn start_one(id: i64) {
    let Some(coro) = with_tasks(|table| table.take_runnable_coro(id)).flatten() else {
        return;
    };
    let outcome = resume_one(coro);
    let cancelled = settle_pass(vec![(id, outcome)], CancelCheck::Check);
    for gone in cancelled {
        gone.release();
    }
}

/// Run the first segment of the coroutine `handle` on the caller's stack, up to
/// its first wait. Called once by the call site, right after
/// [`axle_coro_create`] returned `handle`; the outcome is filed under the handle,
/// so a body that throws before it waits surfaces at the `await`, never here.
///
/// # Safety
///
/// `handle` is the one [`axle_coro_create`] just returned on this thread: the
/// frame it names is whole and has not been resumed.
#[no_mangle]
pub unsafe extern "C" fn axle_coro_start(handle: i64) {
    start_one(handle);
}

/// Resume one machine with the table released and tear its frame down when it
/// finished or raised.
fn resume_one(coro: RunnableCoro) -> ResumeOutcome {
    let RunnableCoro {
        id,
        resume,
        frame,
        frame_size,
        frame_drops,
        frame_drop_count,
        result_drop,
    } = coro;
    // SAFETY: word 0 of a live frame is the `__state` i64 — the layout
    // contract every resume function upholds.
    let state_before = unsafe { *(frame as *const i64) };
    // Saved and restored, not zeroed: an inline await re-enters this round from
    // inside `resume`, and the outer machine must keep its `RESUMING` /
    // `PARK_DEP` or it busy-polls as a plain runnable.
    let prev_resuming = coro::RESUMING.with(|r| r.get());
    let prev_park_dep = coro::PARK_DEP.with(|d| d.get());
    coro::RESUMING.with(|r| r.set(id));
    coro::PARK_DEP.with(|d| d.set(NO_DEPENDENCY));
    // A resume function raises through the exception slot and never unwinds:
    // codegen emits no landing pad, and an `extern "C"` function that panicked
    // aborts at its own boundary.
    let result = resume(frame);
    let park_dep = coro::PARK_DEP.with(|d| d.get());
    coro::RESUMING.with(|r| r.set(prev_resuming));
    coro::PARK_DEP.with(|d| d.set(prev_park_dep));
    // Captured as an owned exception so a later throw on this thread cannot
    // corrupt it.
    if let Some(exception) = capture_pending() {
        // SAFETY: the frame came from `axle_spawn_args_alloc`; the table still
        // marks `id` as running (`take_runnable_tasks` set it, the settle phase
        // clears it), and both `axle_coro_cancel` and a fresh
        // `take_runnable_tasks` pass skip a running entry — so nothing else can
        // touch this frame before it is torn down here.
        unsafe { teardown_coro_frame(frame, frame_size, frame_drops, frame_drop_count) };
        // No valued result on the exception path, so nothing owned to free.
        return ResumeOutcome::Done {
            result: 0,
            exception: Some(exception),
            result_drop: ResultDrop::None,
        };
    }
    // SAFETY: same word-0 contract as above.
    let state_after = unsafe { *(frame as *const i64) };
    if state_after == ASYNC_STATE_DONE {
        // SAFETY: torn down exactly once — the running flag guards it as on the
        // exception path.
        unsafe { teardown_coro_frame(frame, frame_size, frame_drops, frame_drop_count) };
        return ResumeOutcome::Done {
            result,
            exception: None,
            result_drop,
        };
    }
    let state = if state_after != state_before {
        StateWord::Advanced
    } else {
        StateWord::Unchanged
    };
    ResumeOutcome::Yielded { park_dep, state }
}

/// Whether settling a pass looks for rows a cancel marked meanwhile.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CancelCheck {
    /// A cancel request landed during the pass: every row is asked.
    Check,
    /// No cancel request landed: no row can carry one.
    Skip,
}

impl CancelCheck {
    /// `Check` when the pass saw its cancel counter move.
    fn when_observed(observed: bool) -> Self {
        match observed {
            true => Self::Check,
            false => Self::Skip,
        }
    }
}

/// File a pass's outcomes under one table borrow. A row a cancel marked while
/// the round held it leaves the table instead of being filed: what it would
/// have become has no awaiter any more. Returns what those rows still own.
fn settle_pass(
    outcomes: Vec<(i64, ResumeOutcome)>,
    cancel_check: CancelCheck,
) -> Vec<CancelledRelease> {
    let mut cancelled: Vec<CancelledRelease> = Vec::new();
    file_into_tasks(|table| {
        for (id, outcome) in outcomes {
            outcome.forget_holds_once_finished(id);
            if cancel_check == CancelCheck::Check
                && matches!(table.get(&id), Some(TaskEntry::Coro(c)) if c.cancel_requested)
            {
                if outcome.cannot_be_stopped(table, id) {
                    give_up(table, id, outcome);
                    continue;
                }
                // The check above matched this row as a coroutine's.
                if let Some(TaskEntry::Coro(task)) = table.remove(&id) {
                    cancelled.push(CancelledRelease::of(task, outcome));
                }
                continue;
            }
            file_outcome(table, id, outcome);
        }
    });
    cancelled
}

/// File a machine whose cancel must give it up rather than stop it, then
/// abandon it: it runs to its end with nobody waiting, like a task.
fn give_up(table: &mut TaskTable, id: i64, outcome: ResumeOutcome) {
    if let Some(TaskEntry::Coro(c)) = table.get_mut(&id) {
        c.cancel_requested = false;
    }
    match outcome {
        // Taken for this pass and never resumed: back to the queue it left.
        ResumeOutcome::Cancelled => {
            if let Some(TaskEntry::Coro(c)) = table.get_mut(&id) {
                c.running = false;
            }
            table.mark_runnable(id);
        }
        ResumeOutcome::Done { .. } | ResumeOutcome::Yielded { .. } => {
            file_outcome(table, id, outcome)
        }
    }
    table.abandon(id);
}

/// File one outcome whose row carries no cancel request.
fn file_outcome(table: &mut TaskTable, id: i64, outcome: ResumeOutcome) {
    match outcome {
        ResumeOutcome::Done {
            result,
            exception,
            result_drop,
        } => table.insert_done(id, result, exception, result_drop),
        // Reached only for a request, which the caller has already taken off
        // the table.
        ResumeOutcome::Cancelled => {}
        ResumeOutcome::Yielded { park_dep, .. } => file_yield(table, id, park_dep),
    }
}

/// File a machine that yielded: parked on the dependency its re-entry guard
/// found pending, on the wait list its resume registered it on, or runnable
/// when it advanced with nothing to wait for. A wake that reached the row while
/// it ran makes it runnable whatever it answered.
fn file_yield(table: &mut TaskTable, id: i64, park_dep: i64) {
    let Some(TaskEntry::Coro(c)) = table.get_mut(&id) else {
        return;
    };
    c.running = false;
    c.listing = match (park_dep, mem::replace(&mut c.listing, Listing::Unlisted)) {
        (PARKED_ON_WAIT_LIST, listed @ Listing::Listed { .. }) => listed,
        (PARKED_ON_WAIT_LIST, Listing::Unlisted) => Listing::Listed {
            _counted: inbox::current_inbox().waiting(),
        },
        (_, Listing::Listed { .. } | Listing::Unlisted) => Listing::Unlisted,
    };
    match (mem::replace(&mut c.owed_wake, OwedWake::None), park_dep) {
        (OwedWake::WhileRunning, _) | (OwedWake::None, NO_DEPENDENCY) => table.mark_runnable(id),
        (OwedWake::None, PARKED_ON_WAIT_LIST) => {}
        (OwedWake::None, dep) => table.park(id, dep),
    }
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
    let woke = with_tasks(|t| t.owes_wakes() && t.wake_due(Monotonic::now())).unwrap_or_default();
    release_abandoned();
    woke
}
