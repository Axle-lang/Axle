//! The hand-off itself: count it, file the row, give the job to the pool —
//! and the in-place shortcut a thread with nothing else filed may take instead.

use alloc::sync::Arc;

use crate::coro::{OffloadOutcome, OffloadSlot};
use crate::exception::{axle_has_exception, take_pending_exception_pair};
use crate::handle_bind::{mint_handle, HandleOwner};
use crate::inbox;
use crate::sync::Mutex;
use crate::task::tcb::current_task;
use crate::task_table::TaskEntry;
use crate::thread::{file_into_tasks, with_tasks};

/// Hand `work` to the worker pool and return the handle a task parks on.
///
/// The count and the file both precede the hand-off, and each is load-bearing:
/// the row must exist before any worker can kick it (a kick for a row nobody
/// filed is a result dropped on the floor), and `outstanding` must move before
/// the job reaches the pool (a kick counted
/// after it could leave the counter permanently non-zero, and every later park
/// of this carrier paying the long ceiling for a handoff already settled).
pub(crate) fn submit(work: impl FnOnce() -> OffloadOutcome + Send + 'static) -> i64 {
    let handle = mint_handle(HandleOwner::current());
    let slot = Arc::new(OffloadSlot::new());
    let carrier_inbox = inbox::current_inbox();
    carrier_inbox.note_submitted();
    file_into_tasks(|t| {
        t.insert_plain(
            handle,
            TaskEntry::Handoff {
                slot: Arc::clone(&slot),
            },
        )
    });
    crate::coro::offload::submit_handoff(work, slot, carrier_inbox, handle);
    handle
}

/// Whether this thread may run a blocking foreign call in its own frame.
///
/// Never on a task: its carrier shares the thread with the task's siblings.
/// Elsewhere — a synchronous `main`, a worker's body, a coroutine's resume —
/// only on an empty task table, since anything filed is owed a loop. A resume
/// is no exemption: an inline `await` re-enters
/// [`crate::coro_round::run_one_round`] from inside one, and that round saves
/// the enclosing machine's `RESUMING` / `PARK_DEP` for exactly this nesting. A
/// handoff waits on a pool worker, never on a coroutine the round drained, so
/// driving there cannot deadlock.
///
/// An unreadable table answers no: driving costs a pool worker, running in
/// place costs a filed sibling its turn.
fn may_run_in_place() -> bool {
    if current_task().is_some() {
        return false;
    }
    with_tasks(|t| t.is_empty()).unwrap_or(false)
}

/// Hand a blocking closure to the worker pool and return what it produced — or,
/// when [`may_run_in_place`] allows, run it in this frame.
///
/// Otherwise [`submit`] files the row and this frame parks until the worker's
/// kick settles it, so the carrier keeps running the thread's other tasks; a
/// frame that is not a task drives its carrier's loop instead.
///
/// `None` is a claim about the caller's exception slot: the pair is armed — by
/// a closure that raised (re-armed on the carrier by the drain) or one that
/// panicked (funnelled by the worker into an error outcome). The in-place arm
/// asks [`axle_has_exception`] without consuming the slot, so both paths answer
/// the same question and the caller's own poll still finds the pair.
///
/// The value rides an `Arc<Mutex<Option<T>>>` beside the outcome, never in its
/// widened result: the consume path drops an error outcome's result, so a value
/// parked there would leak.
pub fn hand_off_blocking<T>(work: impl FnOnce() -> T + Send + 'static) -> Option<T>
where
    T: Send + 'static,
{
    if may_run_in_place() {
        let value = work();
        // SAFETY: reads this thread's exception slot.
        return if unsafe { axle_has_exception() } {
            None
        } else {
            Some(value)
        };
    }
    // Shared, not a pointer into this frame: a task torn down while its job
    // runs leaves the value to the worker's `Arc`, not to a dead frame.
    let parked: Arc<Mutex<Option<T>>> = Arc::new(Mutex::new(None));
    let worker_parked = Arc::clone(&parked);
    let handle = submit(move || {
        let value = work();
        // A throw on this worker belongs to the job: lift it into the outcome
        // the carrier's drain re-raises.
        // SAFETY: takes this worker thread's own exception slot.
        match unsafe { take_pending_exception_pair() } {
            Some((class, message)) => OffloadOutcome::err(&class, message),
            None => {
                *worker_parked.lock() = Some(value);
                OffloadOutcome::ok(0)
            }
        }
    });
    // SAFETY: `handle` was minted by the `submit` just above, on this thread's
    // carrier — the park a task takes, or the drive a frame with work filed
    // takes.
    unsafe { crate::carrier::axle_await(handle) };
    // Its own statement: as the tail expression the guard's temporary outlives
    // `parked`, and the take would be borrowed from a value already dropped.
    let carried = parked.lock().take();
    carried
}
