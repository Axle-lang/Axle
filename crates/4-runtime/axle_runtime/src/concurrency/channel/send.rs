//! A send: the answer it takes without waiting, and the wait it takes instead.
//!
//! The twin of `recv.rs`, on the same wait: a task parks while the channel is
//! full, a plain frame drives its loop. Every value queued releases the
//! longest-parked receive.

use crate::channel::state::{Channel, Queued};
use crate::wait::{self, poll_or_park, wait_until, Poll, Waiter};

/// What a send that waits answered.
///
/// `Full` is not here: this is the verb that waits for room, so the state "no
/// room" is a step in its wait rather than an answer to its caller. Only
/// [`SendAttempt`] can hold it, and a caller that wants it does not wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    /// The value is at the back of the queue.
    Sent,
    /// The channel is closed, so this value will never be taken. Trying again
    /// never will.
    Closed,
}

/// What a send that does not wait answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendAttempt {
    /// The value is at the back of the queue.
    Sent,
    /// No room right now, and the value is handed back so a caller that can
    /// route it elsewhere still owns it. Trying again later may succeed.
    Full(i64),
    /// The channel is closed, as in [`SendOutcome::Closed`].
    Closed,
}

impl Channel {
    /// Put `value` at the back of the queue, waiting while the channel is full.
    ///
    /// A parked send is woken by a receive that makes room and by the close, and
    /// by nothing else. The value stays in this frame while it waits: a wake
    /// carries nothing, and the send queues its own value when it finds room.
    pub fn send(&self, value: i64) -> SendOutcome {
        let (outcome, receiver) = wait_until(
            &self.queued,
            |queued| &mut queued.send_waiters,
            |queued| self.offer(queued, value),
        );
        // Woken after the lock, never under it — see `recv`.
        wait::wake(receiver);
        outcome
    }

    /// Put `value` at the back of the queue, or answer that the caller has to
    /// wait for room.
    ///
    /// The suspend form of [`Channel::send`]. A pending answer leaves the value
    /// the caller's, to offer again once a receive or the close wakes it.
    pub fn poll_send(&self, value: i64) -> Poll<SendOutcome> {
        let offered = poll_or_park(
            &self.queued,
            |queued| &mut queued.send_waiters,
            |queued| self.offer(queued, value),
        );
        match offered {
            Poll::Ready((outcome, receiver)) => {
                wait::wake(receiver);
                Poll::Ready(outcome)
            }
            Poll::Pending => Poll::Pending,
        }
    }

    /// Put `value` at the back of the queue if it fits right now.
    ///
    /// At capacity this answers [`SendAttempt::Full`] and never
    /// [`SendAttempt::Closed`]: full is "come back later" and closed is "never
    /// come back", and the two are opposite advice to the caller.
    pub fn try_send(&self, value: i64) -> SendAttempt {
        let offered = self.offer(&mut self.queued.lock(), value);
        match offered {
            Poll::Ready((SendOutcome::Sent, receiver)) => {
                wait::wake(receiver);
                SendAttempt::Sent
            }
            Poll::Ready((SendOutcome::Closed, _)) => SendAttempt::Closed,
            Poll::Pending => SendAttempt::Full(value),
        }
    }

    /// One try at queuing `value`, with the lock held: queued — with the receive
    /// it releases — refused for good, or no room yet.
    ///
    /// Closed is read first: a closed channel refuses a send whatever the queue
    /// holds, and it is the one answer a caller must not retry.
    fn offer(&self, queued: &mut Queued, value: i64) -> Poll<(SendOutcome, Option<Waiter>)> {
        if self.is_closed() {
            return Poll::Ready((SendOutcome::Closed, None));
        }
        if !self.has_room(queued) {
            return Poll::Pending;
        }
        queued.values.push_back(value);
        Poll::Ready((SendOutcome::Sent, queued.recv_waiters.pop()))
    }
}
