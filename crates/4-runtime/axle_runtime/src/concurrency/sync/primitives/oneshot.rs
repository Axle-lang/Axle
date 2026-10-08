//! One value handed from one thread to another, waited for under a deadline.
//!
//! # Pipeline role
//!
//! The thread-side hand-off: the resolver thread `std/net` starts to bound a
//! name lookup (`crates/5-stdlib/axle_stdlib/native/net/timeout.rs`) answers
//! the thread that asked through one of these, and that thread waits for the
//! answer with a deadline. It parks an **OS thread**, which is what those two
//! are; a task never waits here — the task-side primitives are
//! [`crate::channel`] and [`crate::wait`].
//!
//! It is a [`Mutex`] and a [`Condvar`] — two things this module already owns —
//! because any crate that would supply it reaches `std`, and a crate the
//! archive links that names `std` puts the panic hook and the backtrace reader
//! in every compiled program.
//!
//! # Entry / exit invariants
//!
//! Entry: nothing; every operation takes the lock itself. Exit: a receive
//! answers the value once it is there, and `None` once the deadline passes or
//! the sending half is dropped without sending — so a sender that dies early
//! releases the receiver rather than leaving it to wait out its deadline.

use alloc::sync::Arc;
use core::time::Duration;

use super::{Condvar, Mutex};
use crate::os_time::Monotonic;

/// What the two halves share.
struct Slot<T> {
    state: Mutex<State<T>>,
    filled: Condvar,
}

/// The value once sent, and whether the sender is gone without sending one.
struct State<T> {
    value: Option<T>,
    abandoned: bool,
}

/// The half that sends the one value.
pub struct OneshotSender<T> {
    slot: Arc<Slot<T>>,
    sent: bool,
}

/// The half that waits for it.
pub struct OneshotReceiver<T> {
    slot: Arc<Slot<T>>,
}

/// A connected pair.
pub fn oneshot<T>() -> (OneshotSender<T>, OneshotReceiver<T>) {
    let slot = Arc::new(Slot {
        state: Mutex::new(State {
            value: None,
            abandoned: false,
        }),
        filled: Condvar::new(),
    });
    (
        OneshotSender {
            slot: Arc::clone(&slot),
            sent: false,
        },
        OneshotReceiver { slot },
    )
}

impl<T> OneshotSender<T> {
    /// Hand `value` over and wake the receiver.
    pub fn send(mut self, value: T) {
        let mut state = self.slot.state.lock();
        state.value = Some(value);
        self.sent = true;
        self.slot.filled.notify_one();
    }
}

impl<T> Drop for OneshotSender<T> {
    /// A sender that goes without sending releases the receiver: waiting out
    /// the deadline would spend it proving something already known.
    fn drop(&mut self) {
        if self.sent {
            return;
        }
        let mut state = self.slot.state.lock();
        state.abandoned = true;
        self.slot.filled.notify_one();
    }
}

impl<T> OneshotReceiver<T> {
    /// The value, once sent within `timeout`; `None` when the time runs out
    /// or the sender was dropped without sending.
    pub fn recv_timeout(self, timeout: Duration) -> Option<T> {
        let deadline = Monotonic::now().saturating_add(timeout);
        let mut state = self.slot.state.lock();
        loop {
            if let Some(value) = state.value.take() {
                return Some(value);
            }
            if state.abandoned {
                return None;
            }
            let now = Monotonic::now();
            if now >= deadline {
                return None;
            }
            // A timeout and a spurious wake are the same event here: the loop
            // re-tests the value, the abandonment and the deadline either way.
            self.slot
                .filled
                .wait_for(&mut state, deadline.saturating_duration_since(now));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_oneshot_delivers_a_value_sent_before_the_wait() {
        let (tx, rx) = oneshot();
        tx.send(7);
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)), Some(7));
    }

    #[test]
    fn test_oneshot_delivers_a_value_sent_from_another_thread() {
        let (tx, rx) = oneshot();
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            tx.send("answer");
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Some("answer"));
        sender.join().expect("the sender ends");
    }

    #[test]
    fn test_oneshot_times_out_when_nothing_is_sent() {
        let (tx, rx) = oneshot::<i32>();
        let start = std::time::Instant::now();
        assert_eq!(rx.recv_timeout(Duration::from_millis(20)), None);
        assert!(start.elapsed() >= Duration::from_millis(20));
        drop(tx);
    }

    /// A sender dropped without sending releases the receiver at once rather
    /// than at its deadline.
    #[test]
    fn test_oneshot_releases_the_receiver_when_the_sender_is_dropped() {
        let (tx, rx) = oneshot::<i32>();
        drop(tx);
        let start = std::time::Instant::now();
        assert_eq!(rx.recv_timeout(Duration::from_secs(30)), None);
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
