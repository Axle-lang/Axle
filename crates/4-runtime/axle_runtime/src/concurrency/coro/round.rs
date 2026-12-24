//! The coroutine resume round — the coroutine-driver half of the loop, beside
//! [`crate::coro_scheduler`]'s IO reactor half. Resumes every registered,
//! non-running coroutine in drained batches, settling each batch under one
//! table borrow ([`crate::coro_settlement`]), through the scheduler's [`advance_io_round`] and
//! [`capture_pending`] so the two halves cannot diverge.

use axle_common::abi::MACHINE_STATE_DONE;

use crate::coro;
use crate::coro::types::ResultDrop;
use crate::coro_scheduler::{advance_io_round, capture_pending};
use crate::coro_settlement::{self, ResumeOutcome, StateWord};
use crate::os_time::Monotonic;
use crate::resume_cells::NO_DEPENDENCY;
use crate::task_table::RunnableCoro;
use crate::thread::{release_abandoned, with_tasks};

/// How many passes one round makes before the rest of the step has its turn. A
/// design bound: a loop whose waits all answer at once is runnable after every
/// pass, and would keep the carrier's tasks, its inbox and its timers waiting
/// for as long as it runs.
pub(crate) const PASSES_PER_ROUND: usize = 32;

/// Resume every registered, non-running coroutine, following chained wakeups
/// for up to [`PASSES_PER_ROUND`] passes. Returns `true` when any resume moved
/// its machine on ([`ResumeOutcome::made_progress`]) — the loop's progress
/// signal.
///
/// The passes are the eager-IO short-circuit: a machine that advances without
/// parking is re-queued and taken by the next one, folding N instantly-resolved
/// awaits into one call.
///
/// A pass that advances **nothing** ends the round even with machines still
/// runnable: a machine woken to look at an answer that has not moved — a
/// spurious wake, a wake owed while it ran — yields unchanged, and draining
/// until empty would spin instead of letting the driver sleep to the nearest
/// deadline.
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
    for _ in 0..PASSES_PER_ROUND {
        // Nothing runnable is what a thread with no table has, so the round
        // ends here rather than spinning.
        with_tasks(|table| table.take_runnable_tasks(&mut batch));
        if batch.is_empty() {
            break;
        }
        let outcomes: Vec<(i64, ResumeOutcome)> = batch
            .drain(..)
            .map(|coro| (coro.id, resume_one(coro)))
            .collect();
        let pass_progressed = outcomes.iter().any(|(_, outcome)| outcome.made_progress());
        coro_settlement::settle_pass(outcomes);
        progressed |= pass_progressed;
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
/// The call site of a machine goes through here, so the body's statements
/// before its first wait run at the call, in the caller's order; so does a
/// carrier that has just taken a spawned coroutine to run. A row that is not a
/// coroutine, or is already running, is left as it is.
pub(crate) fn start_one(id: i64) {
    let Some(coro) = with_tasks(|table| table.take_runnable_coro(id)).flatten() else {
        return;
    };
    let outcome = resume_one(coro);
    coro_settlement::settle_pass(vec![(id, outcome)]);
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
        // clears it), a fresh `take_runnable_tasks` pass skips a running entry
        // and no other door takes a live machine's frame — so nothing else can
        // touch this one before it is torn down here.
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
    if state_after == MACHINE_STATE_DONE {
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
