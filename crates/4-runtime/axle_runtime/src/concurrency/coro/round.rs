//! The coroutine resume round — the coroutine-driver half of the loop, beside
//! [`crate::coro_scheduler`]'s IO reactor half. Resumes every registered,
//! non-running coroutine in drained batches, settling each batch under one
//! table borrow ([`crate::coro_settlement`]), through the scheduler's [`advance_io_round`] and
//! [`capture_pending`] so the two halves cannot diverge.

use axle_common::abi::ASYNC_STATE_DONE;

use crate::coro;
use crate::coro::types::ResultDrop;
use crate::coro_scheduler::{advance_io_round, capture_pending};
use crate::coro_settlement::{self, CancelCheck, ResumeOutcome, StateWord};
use crate::os_time::Monotonic;
use crate::resume_cells::{CANCEL_REQUESTS, NO_DEPENDENCY};
use crate::task_table::{RunnableCoro, TaskEntry};
use crate::thread::{release_abandoned, with_tasks};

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
        let settled =
            coro_settlement::settle_pass(outcomes, CancelCheck::when_observed(cancel_pass));
        // A removed row woke its waiters, which are runnable now: the pass
        // advanced even if no state word changed.
        progressed |= pass_progressed || settled.removed_a_row();
        settled.conclude();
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
/// before its first wait run at the call, in the caller's order; so does a
/// carrier that has just taken a spawned coroutine to run. A row that is not a
/// coroutine, or is already running, is left as it is.
pub(crate) fn start_one(id: i64) {
    let Some(coro) = with_tasks(|table| table.take_runnable_coro(id)).flatten() else {
        return;
    };
    let outcome = resume_one(coro);
    coro_settlement::settle_pass(vec![(id, outcome)], CancelCheck::Check).conclude();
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
        frame,
        result_drop,
    } = coro;
    // SAFETY: word 0 of a live frame is the `__state` i64 — the layout
    // contract every resume function upholds.
    let state_before = unsafe { *(frame.base as *const i64) };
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
    let result = (frame.resume)(frame.base);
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
        unsafe { frame.teardown() };
        // No valued result on the exception path, so nothing owned to free.
        return ResumeOutcome::Done {
            result: 0,
            exception: Some(exception),
            result_drop: ResultDrop::None,
        };
    }
    // SAFETY: same word-0 contract as above.
    let state_after = unsafe { *(frame.base as *const i64) };
    if state_after == ASYNC_STATE_DONE {
        // SAFETY: torn down exactly once — the running flag guards it as on the
        // exception path.
        unsafe { frame.teardown() };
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

/// Whether the row of coroutine `id` carries a cancel that arrived while the
/// round held it.
fn carries_cancel_request(id: i64) -> bool {
    with_tasks(|t| matches!(t.get(&id), Some(TaskEntry::Coro(c)) if c.cancel_requested))
        .unwrap_or(false)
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
