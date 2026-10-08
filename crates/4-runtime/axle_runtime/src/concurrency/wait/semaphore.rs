//! A counting semaphore whose `acquire` parks the task rather than the thread.

use crate::sync::Mutex;

use super::list::{self, WaitList};
use super::{wait_until, Poll};

/// A pool of permits: `acquire` takes one, waiting while none is left, and
/// `release` returns one.
pub struct TaskSemaphore {
    state: Mutex<SemaphoreState>,
}

struct SemaphoreState {
    permits: i32,
    waiters: WaitList,
}

impl TaskSemaphore {
    /// A pool of `permits`; a negative count is read as none.
    pub const fn new(permits: i32) -> TaskSemaphore {
        TaskSemaphore {
            state: Mutex::new(SemaphoreState {
                permits: if permits < 0 { 0 } else { permits },
                waiters: WaitList::new(),
            }),
        }
    }

    /// Take a permit, waiting while none is left.
    pub fn acquire(&self) {
        wait_until(&self.state, |s| &mut s.waiters, SemaphoreState::take);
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
}
