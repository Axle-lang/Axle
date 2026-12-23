//! A receive: the answer it takes without waiting, and the wait it takes
//! instead.
//!
//! The wait is [`crate::wait`]'s: a task parks and lets its carrier run
//! something else, a frame with no stack to suspend drives this thread's loop
//! until the channel can answer. A pop is also the only thing that frees a slot,
//! so it releases the longest-parked send on every value it takes — see
//! `send.rs`.

use crate::channel::state::{Channel, Queued};
use crate::wait::{self, poll_or_park, wait_until, Poll, Waiter};

/// What a receive answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Received {
    /// The value at the head of the queue when the receive looked.
    Value(i64),
    /// End of stream: the channel is closed and the queue is drained.
    Closed,
}

/// What a receive that does not wait answered.
///
/// `Empty` and `Closed` stay distinct: the waiting verb waits on one and
/// answers the other, and a caller here is not made to guess which it got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TryReceived {
    /// The value at the head of the queue when the receive looked.
    Value(i64),
    /// Nothing to take, and the channel is open.
    Empty,
    /// End of stream: the channel is closed and the queue is drained.
    Closed,
}

impl Channel {
    /// Take the value at the head of the queue, waiting for one while the queue
    /// is empty and the channel is open.
    ///
    /// A parked receive is woken by a send and by the close, and by nothing
    /// else.
    pub fn recv(&self) -> Received {
        let (answer, freed) = wait_until(
            &self.queued,
            |queued| &mut queued.recv_waiters,
            |queued| self.take(queued),
        );
        // Woken after the lock, never under it: the wake touches the carrier's
        // table, and the woken task takes this lock again on its way back in.
        wait::wake(freed);
        answer
    }

    /// Take the value at the head of the queue, or answer that the caller has
    /// to wait for one.
    ///
    /// The suspend form of [`Channel::recv`]; a send or the close wakes it.
    pub fn poll_recv(&self) -> Poll<Received> {
        let looked = poll_or_park(
            &self.queued,
            |queued| &mut queued.recv_waiters,
            |queued| self.take(queued),
        );
        match looked {
            Poll::Ready((answer, freed)) => {
                wait::wake(freed);
                Poll::Ready(answer)
            }
            Poll::Pending => Poll::Pending,
        }
    }

    /// Take the value at the head of the queue if one is there, without waiting.
    ///
    /// The one receive a caller reaches from anywhere: it neither parks nor
    /// drives, so it answers the same whether or not the frame that makes it is
    /// a task. A pop frees a slot, so it releases a parked send exactly as a
    /// waiting receive does.
    pub fn try_recv(&self) -> TryReceived {
        let taken = self.take(&mut self.queued.lock());
        match taken {
            Poll::Ready((Received::Value(value), freed)) => {
                wait::wake(freed);
                TryReceived::Value(value)
            }
            Poll::Ready((Received::Closed, _)) => TryReceived::Closed,
            Poll::Pending => TryReceived::Empty,
        }
    }

    /// One look at the queue, with the lock held: the value at the head and the
    /// send it frees a slot for, end of stream, or nothing yet.
    ///
    /// The queue is read before the flag, so a value sent before the close is
    /// delivered rather than reported as end of stream.
    fn take(&self, queued: &mut Queued) -> Poll<(Received, Option<Waiter>)> {
        if let Some(value) = queued.values.pop_front() {
            return Poll::Ready((Received::Value(value), queued.send_waiters.pop()));
        }
        if self.is_closed() {
            return Poll::Ready((Received::Closed, None));
        }
        Poll::Pending
    }
}
