//! A one-shot countdown whose waiters park as tasks rather than as threads.

use core::time::Duration;

use crate::os_time::Monotonic;
use crate::sync::Mutex;

use super::list::{self, WaitList};
use super::{wait_until, wait_until_deadline, Poll};

/// A counter that only goes down: `count_down` takes one off, and a wait ends
/// once it reaches zero — for every waiter at once.
pub struct TaskLatch {
    state: Mutex<LatchState>,
}

struct LatchState {
    count: i32,
    waiters: WaitList,
}

impl TaskLatch {
    /// A latch that opens after `count` count-downs; a count at or below zero
    /// is already open.
    pub const fn new(count: i32) -> TaskLatch {
        TaskLatch {
            state: Mutex::new(LatchState {
                count: if count < 0 { 0 } else { count },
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

    /// Wait until the count reaches zero.
    pub fn wait(&self) {
        wait_until(&self.state, |s| &mut s.waiters, LatchState::open);
    }

    /// Wait until the count reaches zero or `timeout` passes: `true` when the
    /// latch opened, `false` when the time ran out first.
    pub fn wait_for(&self, timeout: Duration) -> bool {
        let deadline = Monotonic::now().saturating_add(timeout);
        wait_until_deadline(&self.state, |s| &mut s.waiters, deadline, LatchState::open).is_some()
    }

    /// The count right now.
    pub fn count(&self) -> i32 {
        self.state.lock().count
    }

    /// How many waiters are registered right now. Test-only, like
    /// [`WaitList::len`].
    #[cfg(test)]
    pub(super) fn registered_waiters(&self) -> usize {
        self.state.lock().waiters.len()
    }
}

impl LatchState {
    fn open(&mut self) -> Poll<()> {
        if self.count == 0 {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}
