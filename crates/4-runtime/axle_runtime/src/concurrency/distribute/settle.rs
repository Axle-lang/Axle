//! What a carrier does with a task's block when the task leaves its stack.
//!
//! Entry: `carrier::step::run_one_task` switched a task in, read the verdict
//! it left behind, and handed over the raw capability to its block and whose
//! table its row is in. Exit: the block is filed back — in this carrier's
//! table, or on the owner's inbox — or handed to the stack pool, and nothing
//! owns it any more.
//!
//! # A parked task stays where it parked
//!
//! A borrowed task that parks stays in the **borrower's** table, and that is not
//! a shortcut: what wakes a parked task is the primitive it parked on — a timer,
//! an armed fd, a handoff slot, a channel, a sibling task — and every one of
//! those a task can name was registered on the carrier it is running on. Sending
//! the block home would put a waiter edge in the owner's table for a dependency
//! the owner has never heard of, and the wake would find nothing to requeue.
//! So the block stays, and only the *result* crosses — see [`crate::loan`].
//!
//! The owner keeps its marker row for the whole loan
//! ([`TaskEntry::OnLoan`](crate::task_table::TaskEntry::OnLoan)), so nothing in
//! its table moves while the task runs elsewhere and its own `await` keeps
//! waiting.
//!
//! # The one thing a borrower must not do
//!
//! Write a `Done` row of its own. The result belongs to the owner's table, and a
//! `Done` left here would answer a consume this carrier never issued while the
//! owner waited forever on a row that would never come. So a borrowed task that
//! finishes removes the row it made while parking and posts the result home.

use crate::coro::types::ResultDrop;
use crate::handle_bind::HandleOwner;
use crate::inbox::Loan;
use crate::stack::pool;
use crate::task::tcb::TaskControlBlock;
use crate::thread::{file_into_tasks, with_tasks};

/// Whose table the running task's row is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunOrigin {
    /// This carrier's own table: it minted the handle and it runs the task.
    Owned,
    /// Another thread's table, which holds the marker row for it: this carrier
    /// is running the task on loan, and the owner is where the result is owed —
    /// a peer carrier, or a thread outside the pool ([`HandleOwner::Unbound`]).
    Borrowed(HandleOwner),
}

/// Suspend the task on `on`, in the table that holds its dependencies.
///
/// `true` when the task now waits — on a row's settle, a timer's deadline, or an
/// offload or thread finishing — and `false` when its dependency already has an
/// answer, so it stays runnable to read it.
/// [`TaskTable::park_stackful`](crate::task_table::TaskTable::park_stackful)
/// owns that question.
pub(crate) fn parked(handle: i64, this: *mut TaskControlBlock, on: i64) -> bool {
    // SAFETY: `this` is the capability `run_one_task` took out of the table, and
    // the task left through a switch — which frees nothing — so the `Box` is
    // reconstructed exactly once on this path.
    let block = unsafe { Box::from_raw(this) };
    with_tasks(|t| t.park_stackful(handle, block, on)).unwrap_or(false)
}

/// File the task back with no queue entry, for the primitive that holds it.
///
/// Nothing is queued: the dependency is the primitive holding the waiter, and it
/// makes the task runnable by [`crate::thread::wake_task_homed`]. `true` because the
/// round has made all the progress this task's state allows — the next step is a
/// task that runs, or an idle park, not a re-check of this one.
pub(crate) fn waiting(handle: i64, this: *mut TaskControlBlock) -> bool {
    // SAFETY: as in `parked`.
    let block = unsafe { Box::from_raw(this) };
    file_into_tasks(|t| t.park_waiting(handle, block));
    true
}

/// Take the result out of a task that returned, and file it where its handle
/// lives.
pub(crate) fn finished(
    origin: RunOrigin,
    handle: i64,
    this: *mut TaskControlBlock,
    result: i64,
) -> bool {
    // SAFETY: as in `parked`.
    let mut block = unsafe { Box::from_raw(this) };
    // Captured on the task's side of the switch, so it can travel to a peer
    // owner with the result.
    let exception = block.outcome.take();
    let release = block.result_release();
    // Releases the task's own arena slot; the stack goes back to the pool.
    pool::give_back(block.into_stack());
    crate::carrier_registry::note_finished();
    match origin {
        RunOrigin::Owned => {
            let result_drop = ResultDrop::of_task(release);
            file_into_tasks(|t| t.insert_done(handle, result, exception, result_drop));
        }
        RunOrigin::Borrowed(owner) => {
            // The row left with the block, so this finds nothing; it keeps a
            // path that files one from answering for another thread's result.
            with_tasks(|t| t.remove(&handle));
            let loan = Loan::Completed {
                handle,
                result,
                exception,
                release,
            };
            crate::loan::post_completed(owner, loan);
        }
    }
    true
}
