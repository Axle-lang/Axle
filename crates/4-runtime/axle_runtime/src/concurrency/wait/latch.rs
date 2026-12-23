//! A one-shot countdown whose waiters park as tasks rather than as threads.

use core::time::Duration;

use crate::os_time::Monotonic;
use crate::sync::Mutex;

use super::closed::{or_closed, Openness};
use super::list::{self, WaitList};
use super::{poll_or_park, poll_or_park_until, wait_until, wait_until_deadline, Closed, Poll};

/// A counter that only goes down: `count_down` takes one off, and a wait ends
/// once it reaches zero — for every waiter at once.
///
/// [`TaskLatch::close`] ends the waits of a latch that will not open any more,
/// which answer [`Closed`] unless the count already reached zero.
pub struct TaskLatch {
    state: Mutex<LatchState>,
}

struct LatchState {
    count: i32,
    closed: Openness,
    waiters: WaitList,
}

impl TaskLatch {
    /// A latch that opens after `count` count-downs; a count at or below zero
    /// is already open.
    pub const fn new(count: i32) -> TaskLatch {
        TaskLatch {
            state: Mutex::new(LatchState {
                count: if count < 0 { 0 } else { count },
                closed: Openness::Open,
                waiters: WaitList::new(),
            }),
        }
    }

    /// Take one off the count. The step that reaches zero wakes every waiter:
    /// the latch is open for all of them, and none of them will close it again.
    pub fn count_down(&self) {
        let waking = {
            let mut state = self.state.lock();
            if state.count == 0 {
                return;
            }
            state.count -= 1;
            if state.count > 0 {
                return;
            }
            state.waiters.drain()
        };
        list::wake_all(waking);
    }

    /// End every wait that has not been satisfied, now and from here on.
    /// Idempotent: the waiters are woken by the first call alone, and they find
    /// the latch closed when they look again. A wake needs no value, so it
    /// happens with the lock released.
    pub fn close(&self) {
        let waking = {
            let mut state = self.state.lock();
            if !state.closed.shut() {
                return;
            }
            state.waiters.drain()
        };
        list::wake_all(waking);
    }

    /// Wait until the count reaches zero; [`Closed`] if the latch closed first.
    pub fn wait(&self) -> Result<(), Closed> {
        wait_until(&self.state, |s| &mut s.waiters, LatchState::open)
    }

    /// Pass the latch if it is open, or answer that the caller has to wait.
    ///
    /// The suspend form of [`TaskLatch::wait`].
    pub fn poll_wait(&self) -> Poll<Result<(), Closed>> {
        poll_or_park(&self.state, |s| &mut s.waiters, LatchState::open)
    }

    /// Wait until the count reaches zero or `timeout` passes: `true` when the
    /// latch opened, `false` when the time ran out first, [`Closed`] when the
    /// latch closed first.
    pub fn wait_for(&self, timeout: Duration) -> Result<bool, Closed> {
        let deadline = Monotonic::now().saturating_add(timeout);
        match wait_until_deadline(&self.state, |s| &mut s.waiters, deadline, LatchState::open) {
            Some(opened) => opened.map(|()| true),
            None => Ok(false),
        }
    }

    /// [`TaskLatch::wait_for`]'s suspend form. It takes the instant and not the
    /// time left, so a resume waits for what remains rather than starting over.
    pub fn poll_wait_until(&self, deadline: Monotonic) -> Poll<Result<bool, Closed>> {
        let answer =
            poll_or_park_until(&self.state, |s| &mut s.waiters, deadline, LatchState::open);
        match answer {
            Poll::Ready(Some(opened)) => Poll::Ready(opened.map(|()| true)),
            Poll::Ready(None) => Poll::Ready(Ok(false)),
            Poll::Pending => Poll::Pending,
        }
    }

    /// The count right now.
    pub fn count(&self) -> i32 {
        self.state.lock().count
    }

    /// How many waiters are registered right now. Test-only, like
    /// [`WaitList::len`].
    #[cfg(test)]
    pub(crate) fn registered_waiters(&self) -> usize {
        self.state.lock().waiters.len()
    }
}

impl LatchState {
    fn open(&mut self) -> Poll<Result<(), Closed>> {
        let reached = if self.count == 0 {
            Poll::Ready(())
        } else {
            Poll::Pending
        };
        or_closed(reached, self.closed)
    }
}
