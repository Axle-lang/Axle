//! Where a wake goes when the table it reached could not apply it.
//!
//! A primitive a task parks on is released by whichever thread runs the code
//! that releases it, and the table a task parks in is the one holding its
//! **block** — the borrower's, when the task was handed to a peer before it
//! ever ran, or the awaiter's, when the awaiter took it back. A local miss is
//! therefore not a failed wake but a wake owed to another thread.
//!
//! The waiter names that thread: it registers with the inbox of the thread that
//! parked it ([`crate::wait::Waiter`]), and a block that has run never moves, so
//! the inbox stays right for as long as the wait lasts. Nothing is looked up
//! afterwards — no holder table, no owner tag — and so a thread outside the
//! pool, which owns nothing a peer could look up, is reached like any carrier.
//!
//! Entry: a handle and the inbox of the thread that parked it. Exit: the wake is
//! applied to this thread's table or posted to that inbox, never both and never
//! nowhere.

use alloc::sync::Arc;

use crate::inbox::CarrierInbox;
use crate::task_table::WakeOutcome;

use super::tasks::with_existing_tasks;

/// Make the task `handle` runnable, on the thread whose inbox is `home`.
///
/// The wake carries nothing: the task re-tests what it waited on when it runs.
/// The common case is a row in this thread's own table; a local miss posts the
/// wake to `home`, whose drain applies it once the task has switched out and
/// its row exists.
pub(crate) fn wake_task_homed(handle: i64, home: &Arc<CarrierInbox>) {
    if with_existing_tasks(|t| t.wake_handle(handle)) == Some(WakeOutcome::Applied) {
        return;
    }
    home.post_wake(handle);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handle_bind::{mint_handle, HandleOwner};

    /// A wake the local table has no row for is posted to the inbox the waiter
    /// named, whatever the handle's owner is: nothing about the handle decides it.
    #[test]
    fn test_a_wake_this_table_declines_is_posted_to_the_home_inbox() {
        let home = Arc::new(CarrierInbox::new());
        let handle = mint_handle(HandleOwner::Unbound);
        wake_task_homed(handle, &home);
        assert_eq!(home.take_woken(), vec![handle]);
    }

    /// The post lands on the named inbox and on no other.
    #[test]
    fn test_a_homed_wake_reaches_only_the_inbox_it_names() {
        let home = Arc::new(CarrierInbox::new());
        let other = Arc::new(CarrierInbox::new());
        let handle = mint_handle(HandleOwner::Unbound);
        wake_task_homed(handle, &home);
        assert!(other.take_woken().is_empty());
        assert_eq!(home.take_woken().len(), 1);
    }
}
