//! A counting semaphore whose `acquire` parks the task rather than the thread.

use crate::sync::Mutex;

use super::closed::{or_closed, Openness};
use super::list::{self, WaitList};
use super::{poll_or_park, wait_until, Closed, Poll};

/// A pool of permits: `acquire` takes one, waiting while none is left, and
/// `release` returns one.
///
/// [`TaskSemaphore::close`] ends the waits of a semaphore nobody can release
/// any more, which answer [`Closed`] unless a permit was there to take.
pub struct TaskSemaphore {
    state: Mutex<SemaphoreState>,
}

struct SemaphoreState {
    permits: i32,
    closed: Openness,
    waiters: WaitList,
}

impl TaskSemaphore {
    /// A pool of `permits`; a negative count is read as none.
    pub const fn new(permits: i32) -> TaskSemaphore {
        TaskSemaphore {
            state: Mutex::new(SemaphoreState {
                permits: if permits < 0 { 0 } else { permits },
                closed: Openness::Open,
                waiters: WaitList::new(),
            }),
        }
    }

    /// Take a permit, waiting while none is left; [`Closed`] if the semaphore
    /// closed with none to take.
    pub fn acquire(&self) -> Result<(), Closed> {
        wait_until(
            &self.state,
            |s| &mut s.waiters,
            SemaphoreState::take_or_closed,
        )
    }

    /// Take a permit, or answer that the caller has to wait for one.
    ///
    /// The suspend form of [`TaskSemaphore::acquire`].
    pub fn poll_acquire(&self) -> Poll<Result<(), Closed>> {
        poll_or_park(
            &self.state,
            |s| &mut s.waiters,
            SemaphoreState::take_or_closed,
        )
    }

    /// Take a permit if one is left; `false` without waiting otherwise.
    pub fn try_acquire(&self) -> bool {
        matches!(self.state.lock().take(), Poll::Ready(()))
    }

    /// Return a permit, and wake the longest waiter to take it.
    ///
    /// One permit, one wake: a woken waiter that finds the permit taken by a
    /// caller that never parked registers again, so the count and the wakes
    /// stay balanced without a hand-off.
    pub fn release(&self) {
        let next = {
            let mut state = self.state.lock();
            state.permits = state.permits.saturating_add(1);
            state.waiters.pop()
        };
        list::wake(next);
    }

    /// End every wait that has not been satisfied, now and from here on.
    /// Idempotent: the waiters are woken by the first call alone, and they find
    /// the semaphore closed when they look again.
    pub fn close(&self) {
        let waking = {
            let mut state = self.state.lock();
            if state.closed == Openness::Shut {
                return;
            }
            state.closed = Openness::Shut;
            state.waiters.drain()
        };
        list::wake_all(waking);
    }

    /// How many permits are left right now.
    pub fn available(&self) -> i32 {
        self.state.lock().permits
    }
}

impl SemaphoreState {
    fn take(&mut self) -> Poll<()> {
        if self.permits > 0 {
            self.permits -= 1;
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    fn take_or_closed(&mut self) -> Poll<Result<(), Closed>> {
        or_closed(self.take(), self.closed)
    }
}
