//! A multi-producer, multi-consumer message queue, bounded or not.
//!
//! # Pipeline role
//!
//! What the language's `Channel` is built on. The stdlib's
//! `UnboundedChannel` / `BoundedChannel` natives own one of these per handle
//! and hand its two halves to Axle code; nothing else in the runtime uses it.
//!
//! # Why it is here rather than taken from a crate
//!
//! It is a [`Mutex`], a [`Condvar`] and a `VecDeque` — the three things this
//! module already owns — and every channel crate that would supply it reaches
//! `std`. A crate the archive links that names `std` puts `std` in the object
//! every compiled program links, and with it the panic hook and the DWARF
//! backtrace reader a stripped binary can never use. The surface actually
//! needed is small enough that borrowing it costs more than writing it.
//!
//! # Entry / exit invariants
//!
//! Entry: nothing. Every operation takes the lock itself.
//!
//! Exit: **the counts are the contract.** A receive answers `Err` exactly when
//! the queue is empty *and* no sender remains, and a send answers `Err`
//! exactly when no receiver remains — so a half that is dropped releases
//! whoever is parked on it rather than leaving them there. Both waits re-test
//! their predicate after every wake, so a spurious one costs a loop and never
//! a wrong answer.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::fmt;
use core::time::Duration;

use super::{Condvar, Mutex};
use crate::os_time::Monotonic;

/// A send that found no receiver left, carrying the message back so a caller
/// that can retry elsewhere still owns it.
#[derive(Debug, PartialEq, Eq)]
pub struct SendError<T>(pub T);

impl<T> fmt::Display for SendError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("sending on a channel with no receiver")
    }
}

/// A receive that found the queue empty and every sender gone.
#[derive(Debug, PartialEq, Eq)]
pub struct RecvError;

impl fmt::Display for RecvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("receiving on a channel with no sender")
    }
}

/// Why a non-blocking send did not go through.
#[derive(Debug, PartialEq, Eq)]
pub enum TrySendError<T> {
    /// The queue is at capacity. Trying again later may succeed.
    Full(T),
    /// No receiver remains. Trying again never will.
    Disconnected(T),
}

/// Why a non-blocking receive found nothing.
#[derive(Debug, PartialEq, Eq)]
pub enum TryRecvError {
    /// Nothing queued, but a sender remains.
    Empty,
    /// Nothing queued and no sender remains.
    Disconnected,
}

/// Why a receive with a deadline produced nothing.
#[derive(Debug, PartialEq, Eq)]
pub enum RecvTimeoutError {
    /// The deadline passed with the queue empty and a sender still live.
    /// Trying again may succeed.
    Timeout,
    /// Nothing queued and no sender remains. Trying again never will.
    Disconnected,
}

impl fmt::Display for RecvTimeoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecvTimeoutError::Timeout => f.write_str("receiving on a channel timed out"),
            RecvTimeoutError::Disconnected => f.write_str("receiving on a channel with no sender"),
        }
    }
}

/// The queue and the two population counts, under one lock.
struct State<T> {
    queue: VecDeque<T>,
    /// Live [`Sender`]s. A receive answers `Err` when this reaches zero and
    /// the queue is drained.
    senders: usize,
    /// Live [`Receiver`]s. A send answers `Err` when this reaches zero.
    receivers: usize,
}

/// What both halves share.
struct Shared<T> {
    state: Mutex<State<T>>,
    /// A message arrived, or the last sender left. Both wake a parked
    /// receiver, and it re-tests which happened.
    filled: Condvar,
    /// Space freed, or the last receiver left. Same for a parked sender.
    drained: Condvar,
    /// `None` for an unbounded channel.
    capacity: Option<usize>,
}

/// The sending half. Cloning it adds a producer.
pub struct Sender<T> {
    shared: Arc<Shared<T>>,
}

/// The receiving half. Cloning it adds a consumer.
pub struct Receiver<T> {
    shared: Arc<Shared<T>>,
}

/// A channel that never refuses a send for want of space.
pub fn unbounded<T>() -> (Sender<T>, Receiver<T>) {
    build(None)
}

/// A channel holding at most `capacity` messages; a send beyond that blocks
/// until a receive makes room.
///
/// A capacity of zero is read as one. A true rendezvous channel — where a send
/// completes only once a receiver has taken the message — is a different
/// synchronisation contract, and answering it with a silent deadlock would be
/// the worst of the three ways to handle a caller who asked for it.
pub fn bounded<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    build(Some(capacity.max(1)))
}

fn build<T>(capacity: Option<usize>) -> (Sender<T>, Receiver<T>) {
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            queue: VecDeque::new(),
            senders: 1,
            receivers: 1,
        }),
        filled: Condvar::new(),
        drained: Condvar::new(),
        capacity,
    });
    (
        Sender {
            shared: Arc::clone(&shared),
        },
        Receiver { shared },
    )
}

impl<T> Sender<T> {
    /// Queue `value`, blocking while the channel is full.
    ///
    /// `Err` only when no receiver remains — a full channel is a wait, not a
    /// refusal, because a receiver can still make room.
    pub fn send(&self, value: T) -> Result<(), SendError<T>> {
        let mut state = self.shared.state.lock();
        loop {
            if state.receivers == 0 {
                return Err(SendError(value));
            }
            if self
                .shared
                .capacity
                .is_none_or(|cap| state.queue.len() < cap)
            {
                state.queue.push_back(value);
                // Notified with the lock still held: the runtime's `Condvar`
                // does not require it dropped first, and releasing early would
                // let a woken receiver find the queue and the counts in a
                // state this send has not finished writing.
                self.shared.filled.notify_one();
                return Ok(());
            }
            self.shared.drained.wait(&mut state);
        }
    }

    /// Queue `value` if it fits right now.
    pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        let mut state = self.shared.state.lock();
        if state.receivers == 0 {
            return Err(TrySendError::Disconnected(value));
        }
        if self
            .shared
            .capacity
            .is_some_and(|cap| state.queue.len() >= cap)
        {
            return Err(TrySendError::Full(value));
        }
        state.queue.push_back(value);
        self.shared.filled.notify_one();
        Ok(())
    }
}

impl<T> Receiver<T> {
    /// Take the oldest message, blocking while the channel is empty.
    ///
    /// `Err` only once the queue is drained **and** every sender is gone: a
    /// message queued before the last sender left is still delivered, which is
    /// what makes `close()` mean "no more will come" rather than "lose what is
    /// in flight".
    pub fn recv(&self) -> Result<T, RecvError> {
        let mut state = self.shared.state.lock();
        loop {
            if let Some(value) = state.queue.pop_front() {
                self.shared.drained.notify_one();
                return Ok(value);
            }
            if state.senders == 0 {
                return Err(RecvError);
            }
            self.shared.filled.wait(&mut state);
        }
    }

    /// Take the oldest message, waiting at most `timeout` for one.
    ///
    /// The deadline is computed once and re-read after every wake, rather than
    /// the full `timeout` being re-armed each round: [`Condvar::wait_for`] may
    /// return early having been notified of nothing, so re-arming would let a
    /// channel that is woken repeatedly wait an unbounded total while still
    /// calling itself bounded.
    ///
    /// **Which way an unreadable clock runs.** [`Monotonic::now`] answers its
    /// maximum when the platform refuses the clock, so the deadline is already
    /// behind and this reports [`RecvTimeoutError::Timeout`] without parking.
    /// The caller is told nothing arrived, which it can retry; the other
    /// direction would be a wait with no bound on a platform that has just
    /// said it cannot measure one.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<T, RecvTimeoutError> {
        let deadline = Monotonic::now().saturating_add(timeout);
        let mut state = self.shared.state.lock();
        loop {
            if let Some(value) = state.queue.pop_front() {
                self.shared.drained.notify_one();
                return Ok(value);
            }
            if state.senders == 0 {
                return Err(RecvTimeoutError::Disconnected);
            }
            let remaining = deadline.saturating_duration_since(Monotonic::now());
            if remaining.is_zero() {
                return Err(RecvTimeoutError::Timeout);
            }
            self.shared.filled.wait_for(&mut state, remaining);
        }
    }

    /// Take the oldest message if one is queued right now.
    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        let mut state = self.shared.state.lock();
        if let Some(value) = state.queue.pop_front() {
            self.shared.drained.notify_one();
            return Ok(value);
        }
        if state.senders == 0 {
            return Err(TryRecvError::Disconnected);
        }
        Err(TryRecvError::Empty)
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        self.shared.state.lock().senders += 1;
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<T> Clone for Receiver<T> {
    fn clone(&self) -> Self {
        self.shared.state.lock().receivers += 1;
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock();
        state.senders = state.senders.saturating_sub(1);
        if state.senders == 0 {
            // `notify_all`, not `notify_one`: every parked receiver is now
            // waiting for something that can never arrive, and waking one
            // would leave the rest there for the life of the process.
            self.shared.filled.notify_all();
        }
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock();
        state.receivers = state.receivers.saturating_sub(1);
        if state.receivers == 0 {
            // As above, for senders parked on a full queue nothing will drain.
            self.shared.drained.notify_all();
        }
    }
}

/// Both halves cross threads, and both are shared between them, for exactly
/// `T: Send`.
///
/// **Asserted, not asserted-into-existence.** `Shared<T>` is a
/// [`Mutex<State<T>>`], two [`Condvar`]s and an `Option<usize>`, every one of
/// which is already `Send + Sync` for `T: Send` — so `Arc<Shared<T>>` is, and
/// the two halves derive these bounds on their own. Writing `unsafe impl` here
/// would add nothing and cost the check: a later field that is *not* thread-safe
/// — a `Cell`, an `Rc`, a raw pointer — would be waved through in silence, and
/// a `Sender` would keep crossing threads it must not. This makes the compiler
/// re-prove it on every edit instead.
// Never called and never named again — the obligation is the whole point, and
// it is discharged at type-check.
#[allow(dead_code)]
trait CrossesThreads: Send + Sync {}
impl<T: Send> CrossesThreads for Sender<T> {}
impl<T: Send> CrossesThreads for Receiver<T> {}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicBool, Ordering};
    use core::time::Duration;
    use std::thread;

    /// The ordinary path: what goes in comes out, oldest first.
    #[test]
    fn test_unbounded_delivers_in_order() {
        let (tx, rx) = unbounded();
        for i in 0..4 {
            tx.send(i).expect("a live receiver");
        }
        for i in 0..4 {
            assert_eq!(rx.recv(), Ok(i));
        }
    }

    /// A message queued before the last sender left is still delivered. This
    /// is what makes closing a channel mean "no more will come" rather than
    /// "lose what is in flight".
    #[test]
    fn test_messages_queued_before_the_last_sender_left_still_arrive() {
        let (tx, rx) = unbounded();
        tx.send(7).expect("a live receiver");
        drop(tx);
        assert_eq!(
            rx.recv(),
            Ok(7),
            "a queued message was lost with its sender"
        );
        assert_eq!(rx.recv(), Err(RecvError), "and then the channel is done");
    }

    /// A receive that cannot ever be satisfied answers instead of parking.
    #[test]
    fn test_recv_on_a_channel_with_no_sender_is_an_error_not_a_park() {
        let (tx, rx) = unbounded::<i32>();
        drop(tx);
        assert_eq!(rx.recv(), Err(RecvError));
        assert_eq!(rx.try_recv(), Err(TryRecvError::Disconnected));
    }

    /// And a send with nobody left to receive hands the message back, so a
    /// caller that can route it elsewhere still owns it.
    #[test]
    fn test_send_with_no_receiver_returns_the_message() {
        let (tx, rx) = unbounded();
        drop(rx);
        assert_eq!(tx.send(9), Err(SendError(9)));
        assert_eq!(tx.try_send(9), Err(TrySendError::Disconnected(9)));
    }

    /// A bounded channel refuses a non-blocking send at capacity, and says
    /// *full* rather than *disconnected* — the two are opposite advice.
    #[test]
    fn test_try_send_at_capacity_reports_full_not_disconnected() {
        let (tx, rx) = bounded(1);
        tx.try_send(1).expect("room for the first");
        assert_eq!(tx.try_send(2), Err(TrySendError::Full(2)));
        assert_eq!(rx.try_recv(), Ok(1));
        tx.try_send(2).expect("the receive made room");
    }

    /// An empty channel with a live sender is *empty*, not disconnected: the
    /// caller should come back, and the other answer would tell it not to.
    #[test]
    fn test_try_recv_on_an_empty_live_channel_reports_empty() {
        let (_tx, rx) = unbounded::<i32>();
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    }

    /// A capacity of zero is served as one. The alternative — a rendezvous
    /// channel — is a different contract, and a silent deadlock is the worst
    /// of the three ways to answer a caller who asked for it.
    #[test]
    fn test_zero_capacity_is_served_as_one_not_as_a_deadlock() {
        let (tx, rx) = bounded(0);
        tx.try_send(1)
            .expect("a zero-capacity channel still takes one");
        assert_eq!(rx.try_recv(), Ok(1));
    }

    /// How long a released waiter is given before the test calls it stuck.
    /// Generous: it bounds a failure, and never a passing run.
    const RELEASE_DEADLINE: Duration = Duration::from_secs(5);

    /// Whether `waiter` finished inside [`RELEASE_DEADLINE`].
    ///
    /// A bounded wait, not a `join()`: a wake that never comes must make the
    /// test **fail**, and a bare join would hang the run instead — green
    /// forever is indistinguishable from red forever to a CI that timed out.
    fn joined_within(waiter: &thread::JoinHandle<Result<i32, RecvError>>) -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < RELEASE_DEADLINE {
            if waiter.is_finished() {
                return true;
            }
            thread::yield_now();
        }
        false
    }

    /// A sender dropped while a receiver is **parked** has to wake it.
    ///
    /// The `parked` flag is what makes this a test of the wake rather than of
    /// the scheduler: without it, a `drop(tx)` that ran before the receiver
    /// reached `recv` takes the "no sender, queue empty" branch and answers
    /// immediately — so the test would pass with `Drop for Sender`'s
    /// `notify_all` deleted. The flag is raised on the receiving side, and the
    /// main thread waits for it before dropping anything.
    #[test]
    fn test_dropping_the_last_sender_wakes_a_parked_receiver() {
        let (tx, rx) = unbounded::<i32>();
        let parked = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&parked);
        let waiter = thread::spawn(move || {
            flag.store(true, Ordering::SeqCst);
            rx.recv()
        });
        while !parked.load(Ordering::SeqCst) {
            thread::yield_now();
        }
        // The store above happens just before `recv`, so the receiver is at or
        // inside the park by now; a scheduler slow enough to falsify that
        // costs a spurious pass, never a spurious failure.
        thread::sleep(Duration::from_millis(20));

        drop(tx);
        assert!(
            joined_within(&waiter),
            "the parked receiver was never woken — `Drop for Sender` owes it a notify"
        );
        assert_eq!(waiter.join().expect("the receiver thread"), Err(RecvError));
    }

    /// The mirror, for the other half: a `send` blocked on a full channel is
    /// released when the last receiver goes, rather than parked forever on
    /// space nothing will ever make.
    #[test]
    fn test_dropping_the_last_receiver_wakes_a_blocked_sender() {
        let (tx, rx) = bounded::<i32>(1);
        tx.send(1).expect("the first fits");
        let parked = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&parked);
        let sender = thread::spawn(move || {
            flag.store(true, Ordering::SeqCst);
            tx.send(2)
        });
        while !parked.load(Ordering::SeqCst) {
            thread::yield_now();
        }
        thread::sleep(Duration::from_millis(20));

        drop(rx);
        let start = std::time::Instant::now();
        while start.elapsed() < RELEASE_DEADLINE && !sender.is_finished() {
            thread::yield_now();
        }
        assert!(
            sender.is_finished(),
            "the blocked sender was never woken — `Drop for Receiver` owes it a notify"
        );
        assert_eq!(
            sender.join().expect("the sender thread"),
            Err(SendError(2)),
            "and it is handed its message back"
        );
    }

    /// Several producers and one consumer: every message arrives exactly once.
    #[test]
    fn test_many_senders_deliver_every_message_once() {
        let (tx, rx) = unbounded();
        let producers: Vec<_> = (0..4)
            .map(|i| {
                let tx = tx.clone();
                thread::spawn(move || tx.send(i).expect("a live receiver"))
            })
            .collect();
        for p in producers {
            p.join().expect("a producer thread");
        }
        drop(tx);

        let mut seen: Vec<i32> = Vec::new();
        while let Ok(v) = rx.recv() {
            seen.push(v);
        }
        seen.sort_unstable();
        assert_eq!(seen, vec![0, 1, 2, 3]);
    }
    /// A deadline that passes with nothing queued reports itself, and does so
    /// having actually waited — a `recv_timeout` that returned instantly would
    /// pass an "is it Err" assertion while bounding nothing.
    #[test]
    fn test_recv_timeout_reports_its_deadline_and_waits_for_it() {
        let (tx, rx) = unbounded::<i32>();
        let start = std::time::Instant::now();
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(40)),
            Err(RecvTimeoutError::Timeout)
        );
        assert!(
            start.elapsed() >= Duration::from_millis(25),
            "the deadline was not waited on",
        );
        drop(tx);
    }

    /// A message that arrives inside the window is delivered, and the call
    /// returns on the message rather than on the deadline.
    #[test]
    fn test_recv_timeout_takes_a_message_that_arrives_inside_the_window() {
        let (tx, rx) = unbounded();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            tx.send(7).expect("a live receiver");
        });
        let start = std::time::Instant::now();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(7));
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "the call waited for the deadline instead of the message",
        );
    }

    /// Every sender gone is not the same answer as a deadline passing: one is
    /// worth retrying and the other never is.
    #[test]
    fn test_recv_timeout_separates_a_closed_channel_from_a_passed_deadline() {
        let (tx, rx) = unbounded::<i32>();
        drop(tx);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(30)),
            Err(RecvTimeoutError::Disconnected),
            "a closed channel must not wait for the deadline",
        );
    }

    /// A message queued before the last sender left is still delivered — the
    /// same rule `recv` follows, checked here because `recv_timeout` tests the
    /// two conditions in its own order.
    #[test]
    fn test_recv_timeout_drains_before_it_reports_a_closed_channel() {
        let (tx, rx) = unbounded();
        tx.send(3).expect("a live receiver");
        drop(tx);
        assert_eq!(rx.recv_timeout(Duration::from_millis(10)), Ok(3));
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(10)),
            Err(RecvTimeoutError::Disconnected)
        );
    }
}
