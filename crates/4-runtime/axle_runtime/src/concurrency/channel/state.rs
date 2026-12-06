//! The channel's state: the values sent, the tasks waiting for one or for room,
//! and whether the channel is still open.
//!
//! Everything a receive and a send decide on lives under one lock, and every
//! release path — a send, a receive that makes room, and the close — goes
//! through it. Keeping the facts in one place is what makes "a wake is a
//! permission to look" true: what a woken task re-reads is what a release wrote.

use alloc::collections::VecDeque;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::sync::Mutex;
use crate::wait::WaitList;

/// A channel between tasks: many senders, many receivers, values handed out in
/// the order they were sent, and — when bounded — a send that waits for room.
///
/// A receive waits while the queue is empty and the channel is open, and
/// answers [`Received::Closed`](crate::channel::Received::Closed) once it is
/// closed and drained — see [`Channel::recv`]. A send waits while the queue is
/// at capacity, and answers closed once the channel is — see [`Channel::send`].
pub struct Channel {
    pub(super) queued: Mutex<Queued>,
    /// Set once by [`Channel::close`]; the only transition that matters is the
    /// one into it, which wakes every waiter because nothing else ever will.
    pub(super) closed: AtomicBool,
    /// The most values the queue holds, or `None` when a send never waits.
    pub(super) capacity: Option<usize>,
}

/// What the lock guards: the values sent and not yet taken, and the tasks
/// waiting for one or for room.
///
/// A waiter takes itself off its list once its wait is over: a stale handle
/// would spend a release's one wake on nothing.
pub(super) struct Queued {
    pub(super) values: VecDeque<i64>,
    /// The tasks parked with nothing to take.
    pub(super) recv_waiters: WaitList,
    /// The tasks parked with no room to send into.
    pub(super) send_waiters: WaitList,
}

impl Channel {
    /// An empty, open channel that never refuses a send for want of room.
    ///
    /// `const`, like the [`sync`](crate::sync) primitives, so a channel is
    /// constructible where a `LazySlot` would need a first-use gate.
    pub const fn unbounded() -> Self {
        Self::with_capacity(None)
    }

    /// An empty, open channel holding at most `capacity` values; a send beyond
    /// that waits for a receive to make room.
    ///
    /// A capacity of zero is read as one. A true rendezvous channel — where a
    /// send completes only once a receiver has taken the value — is a different
    /// synchronisation contract, and answering it anyway has worse failure
    /// modes than granting the slot: a silent deadlock, or every send refused
    /// for want of room the channel in fact has.
    pub const fn bounded(capacity: usize) -> Self {
        // Not `capacity.max(1)`: `Ord::max` is not a const method.
        Self::with_capacity(Some(if capacity == 0 { 1 } else { capacity }))
    }

    const fn with_capacity(capacity: Option<usize>) -> Self {
        Self {
            queued: Mutex::new(Queued {
                values: VecDeque::new(),
                recv_waiters: WaitList::new(),
                send_waiters: WaitList::new(),
            }),
            closed: AtomicBool::new(false),
            capacity,
        }
    }

    /// Whether the channel is closed: an empty queue is then end of stream, and
    /// a receive answers it instead of parking on a value nothing can send. A
    /// send answers the same way, since a closed channel takes no more values.
    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Whether a value fits right now: unbounded always does, a bounded channel
    /// while the queue holds fewer than its capacity.
    pub(super) fn has_room(&self, queued: &Queued) -> bool {
        self.capacity.is_none_or(|cap| queued.values.len() < cap)
    }

    /// How many tasks are parked in a receive right now.
    ///
    /// The rendezvous a test that wakes a task **on another carrier** needs: the
    /// send has to be issued against a receive that has already parked, and
    /// "probably parked by now" is what makes such a test pass or fail by luck.
    #[cfg(test)]
    pub(crate) fn recv_waiter_count(&self) -> usize {
        self.queued.lock().recv_waiters.len()
    }

    /// How many tasks are parked in a send right now — the send half's twin of
    /// [`Channel::recv_waiter_count`].
    #[cfg(test)]
    pub(crate) fn send_waiter_count(&self) -> usize {
        self.queued.lock().send_waiters.len()
    }

    /// Close the channel: no send is taken from here on, and a receive answers
    /// end of stream once the queue is drained.
    ///
    /// The close wakes every task parked in a receive, since the value it waits
    /// for can no longer come, and every task parked in a send, which re-tests,
    /// finds the channel closed and answers so rather than waiting for room it
    /// can never use.
    ///
    /// **A second close is a no-op.** A handle's own teardown reaches this door
    /// after the user's `close`, so a second call is one a correct program
    /// makes.
    pub fn close(&self) {
        let waking = {
            let mut queued = self.queued.lock();
            if self.closed.swap(true, Ordering::AcqRel) {
                return;
            }
            let mut waking = queued.recv_waiters.drain();
            waking.extend(queued.send_waiters.drain());
            waking
        };
        crate::wait::wake_all(waking);
    }
}

/// The channel [`Channel::unbounded`] builds: empty and open.
impl Default for Channel {
    fn default() -> Self {
        Self::unbounded()
    }
}
