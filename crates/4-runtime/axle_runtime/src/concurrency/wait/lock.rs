//! A re-entrant lock whose owner is the running task — what `synchronized` and
//! `ReentrantLock` are.

use crate::sync::{current_tid, Mutex};

use super::closed::{or_closed, Openness};
use super::list::{self, WaitList, Waiter};
use super::{poll_or_park, wait_until_spinning, Closed, Holder, Poll};

/// A re-entrant lock owned by a [`Holder`].
///
/// Re-entrant for its owner — the same task, or the same plain frame, may take
/// it again and must release it as many times — and exclusive against every
/// other holder, a sibling task on the same thread included. A contended
/// acquire spins briefly while the owner runs on another thread, then parks a
/// task or drives a plain frame's loop (see the parent module), so the owner
/// can always run to its release.
///
/// A release frees the lock and wakes the longest waiter; it does not hand the
/// lock over. A hand-off would keep the lock idle for the whole cross-thread
/// wake, and every acquisition in a contended loop would pay that latency in
/// series; freeing it lets a holder already running take it while the woken
/// waiter is on its way, and the woken waiter looks again.
///
/// [`TaskLock::close`] ends the waits of a lock nobody can release any more:
/// they answer [`Closed`] unless the lock was free for them.
pub struct TaskLock {
    state: Mutex<LockState>,
}

struct LockState {
    owner: Option<Holder>,
    /// The thread the owner took the lock on: what tells a waiter whether the
    /// owner may be running while it spins.
    owner_thread: u64,
    depth: u32,
    closed: Openness,
    waiters: WaitList,
}

/// A release the caller had no right to make: it does not hold the lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotHeld;

impl TaskLock {
    /// An unlocked lock.
    pub const fn new() -> TaskLock {
        TaskLock {
            state: Mutex::new(LockState {
                owner: None,
                owner_thread: 0,
                depth: 0,
                closed: Openness::Open,
                waiters: WaitList::new(),
            }),
        }
    }

    /// Take the lock, waiting while another holder has it; [`Closed`] if the
    /// lock closed while it was taken.
    pub fn lock(&self) -> Result<(), Closed> {
        let me = Holder::current();
        wait_until_spinning(
            &self.state,
            |s| &mut s.waiters,
            LockState::owner_runs_elsewhere,
            |s| or_closed(s.take(me), s.closed),
        )
    }

    /// Take the lock, or answer that the caller has to wait for it.
    ///
    /// The suspend form of [`TaskLock::lock`]. A resume does not spin: the
    /// carrier it runs on is the one the other machines of its thread need.
    pub fn poll_lock(&self) -> Poll<Result<(), Closed>> {
        let me = Holder::current();
        poll_or_park(
            &self.state,
            |s| &mut s.waiters,
            |s| or_closed(s.take(me), s.closed),
        )
    }

    /// End every wait that has not been satisfied, now and from here on.
    /// Idempotent: the waiters are woken by the first call alone, and they find
    /// the lock closed when they look again.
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

    /// Take the lock if no other holder has it; `false` without waiting
    /// otherwise.
    pub fn try_lock(&self) -> bool {
        matches!(self.state.lock().take(Holder::current()), Poll::Ready(()))
    }

    /// Release one acquisition. The last one frees the lock and wakes the
    /// longest-waiting holder.
    ///
    /// A release by a caller that does not hold the lock is refused and changes
    /// nothing: obeying it would free a critical section its owner is still in.
    pub fn unlock(&self) -> Result<(), NotHeld> {
        let next = self.release()?;
        list::wake(next);
        Ok(())
    }

    /// [`TaskLock::unlock`] without the wake: the waiter the release owes one
    /// to, for a caller that must let go of a lock of its own before waking it.
    pub(crate) fn release(&self) -> Result<Option<Waiter>, NotHeld> {
        let me = Holder::current();
        let mut state = self.state.lock();
        if state.owner != Some(me) {
            return Err(NotHeld);
        }
        state.depth = state.depth.saturating_sub(1);
        if state.depth > 0 {
            return Ok(None);
        }
        state.owner = None;
        me.let_go();
        Ok(state.waiters.pop())
    }

    /// Whether any holder has the lock.
    pub fn is_locked(&self) -> bool {
        self.state.lock().owner.is_some()
    }

    /// Whether the calling frame holds the lock.
    pub fn is_held_by_current(&self) -> bool {
        self.state.lock().owner == Some(Holder::current())
    }
}

impl Default for TaskLock {
    fn default() -> Self {
        TaskLock::new()
    }
}

impl LockState {
    /// Take the lock for `me` if it is free or already `me`'s.
    fn take(&mut self, me: Holder) -> Poll<()> {
        match self.owner {
            None => {
                me.took_hold();
                self.owner = Some(me);
                self.owner_thread = current_tid();
                self.depth = 1;
                Poll::Ready(())
            }
            Some(owner) if owner == me => {
                let Some(depth) = self.depth.checked_add(1) else {
                    crate::diag::abort_with_diag(format_args!(
                        "a reentrant lock was re-entered past its depth counter"
                    ))
                };
                self.depth = depth;
                Poll::Ready(())
            }
            Some(_) => Poll::Pending,
        }
    }

    /// Whether a waiter refused by [`LockState::take`] may see the lock freed
    /// without a wake: only when the owner took it on another thread.
    fn owner_runs_elsewhere(&self) -> bool {
        self.owner.is_some() && self.owner_thread != current_tid()
    }
}
