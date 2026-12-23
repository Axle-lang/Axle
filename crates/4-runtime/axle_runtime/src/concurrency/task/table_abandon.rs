//! A task whose awaiter stopped waiting for it.
//!
//! A `.timeout` that expires gives up on the handle, not on the task: the task
//! owns a stack and may hold a lock, so nothing can stop it from outside, and
//! it runs on to its end. A coroutine a `spawn` made is a task like any other
//! and is given up on the same way: what a program observes of a timeout does
//! not depend on whether its task kept a stack. So is a called one while it may
//! be registered on a primitive's wait list — torn down, it would leave
//! its entry there for a release to spend its one wake on — or while it holds
//! a primitive, which a teardown would leave held by nobody alive.
//!
//! What changes is who owns its outcome — nobody — so the row is hidden from
//! every consuming and peeking verb at once, and the outcome the task
//! eventually settles is released instead of filed.
//!
//! Entry: [`crate::coro::consume::axle_coro_cancel`] on a handle whose row is
//! a live task, or a coroutine that may be listed or holds a primitive. Exit:
//! the outcome reaches [`TaskTable::insert_done`], which diverts it here; the next round of the loop releases it with the table
//! borrow dropped ([`TaskTable::take_released_later`]).

use crate::coro::types::{Listing, ResultDrop};
use crate::coro::StashedException;
use crate::wait;

use super::{TaskEntry, TaskTable};

/// The outcome of a task nobody will consume, held until the table borrow is
/// released.
pub(crate) struct AbandonedOutcome {
    pub(super) result: i64,
    pub(super) exception: Option<StashedException>,
    pub(super) result_drop: ResultDrop,
}

impl AbandonedOutcome {
    /// Release the result and discard the raise the task ended with.
    ///
    /// # Safety
    ///
    /// Called once per outcome, with this thread's task table not borrowed: a
    /// destructor the release runs may enter the runtime.
    pub(crate) unsafe fn release(self) {
        // SAFETY: the outcome left the table when it was diverted, so this is
        // the only call that will ever observe `result` — the contract
        // `ResultDrop::release` states.
        unsafe { self.result_drop.release(self.result) };
        if let Some(exception) = self.exception {
            // SAFETY: an abandoned outcome is never re-stashed; this is the
            // capture's only owner.
            unsafe { exception.discard() };
        }
    }
}

impl TaskTable {
    /// Whether a cancel must give `handle` up rather than stop it: a task, here
    /// or on loan, a coroutine a `spawn` made, or one that may be registered on
    /// a wait list or holds a primitive.
    pub(crate) fn cannot_be_stopped(&self, handle: i64) -> bool {
        match self.map.get(&handle) {
            Some(TaskEntry::Stackful(_)) | Some(TaskEntry::OnLoan) => true,
            Some(TaskEntry::Coro(coroutine)) => {
                coroutine.origin.is_spawned()
                    || matches!(coroutine.listing, Listing::Listed { .. })
                    || wait::coroutine_holds_a_primitive(handle)
            }
            Some(TaskEntry::Thread(_))
            | Some(TaskEntry::Done { .. })
            | Some(TaskEntry::Timer { .. })
            | Some(TaskEntry::Io(_))
            | Some(TaskEntry::Offload(_))
            | Some(TaskEntry::Handoff { .. })
            | None => false,
        }
    }

    /// Stop waiting on `handle`. `true` when [`Self::cannot_be_stopped`] holds
    /// for it, and it is now abandoned.
    pub(crate) fn abandon(&mut self, handle: i64) -> bool {
        let live = self.cannot_be_stopped(handle);
        if live {
            self.abandoned.insert(handle);
        }
        live
    }

    /// The row a verb that consumes or peeks at `handle` sees: none for a task
    /// that was abandoned, which reads exactly as a consumed handle.
    pub(crate) fn row(&self, handle: i64) -> Option<&TaskEntry> {
        if self.abandoned.contains(&handle) {
            return None;
        }
        self.map.get(&handle)
    }

    /// Whether the task `handle` names was abandoned.
    pub(super) fn is_abandoned(&self, handle: i64) -> bool {
        self.abandoned.contains(&handle)
    }

    /// Take the settled outcome of the abandoned task `handle` instead of filing
    /// it: the row it kept goes, anything parked on it is woken to find it gone,
    /// and the outcome waits for [`TaskTable::take_released_later`].
    pub(super) fn release_later(&mut self, handle: i64, outcome: AbandonedOutcome) {
        self.abandoned.remove(&handle);
        self.remove(&handle);
        self.released_later.push(outcome);
    }

    /// The outcomes of abandoned tasks that finished, for the caller to release
    /// once it has let go of the table.
    pub(crate) fn take_released_later(&mut self) -> Vec<AbandonedOutcome> {
        core::mem::take(&mut self.released_later)
    }
}

#[cfg(test)]
mod tests {
    use crate::coro::types::ResultDrop;
    use crate::task_table::{TaskEntry, TaskTable};

    /// An abandoned task's outcome is released, never filed: no verb could
    /// consume a row nobody waits on, so a `Done` left behind would be a leak.
    #[test]
    fn test_insert_done_diverts_the_outcome_of_an_abandoned_task() {
        let mut table = TaskTable::default();
        table.insert_plain(7, TaskEntry::OnLoan);
        assert!(table.abandon(7));
        assert!(
            table.row(7).is_none(),
            "an abandoned task reads as consumed"
        );
        table.insert_done(7, 3, None, ResultDrop::None);
        assert!(table.get(&7).is_none(), "no row is filed for it");
        assert_eq!(table.take_released_later().len(), 1);
    }

    /// Only a live task is abandoned: a handle with no row, or one already
    /// settled, is the coroutine engine's cancel to answer.
    #[test]
    fn test_abandon_refuses_a_handle_that_is_not_a_live_task() {
        let mut table = TaskTable::default();
        assert!(!table.abandon(9));
        table.insert_done(9, 1, None, ResultDrop::None);
        assert!(!table.abandon(9));
        assert!(table.row(9).is_some());
    }
}
