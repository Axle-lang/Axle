//! The condition variable the offload pool parks its workers on.
//!
//! Entry: [`Condvar::new`] is `const`, so one may live in a `static` beside
//! the mutex it is paired with. Exit: a wait releases the guard's mutex for
//! the duration of the park and holds it again on return, so the caller's
//! borrow stays valid across the call.
//!
//! A wake is a **hint**: the platform primitives underneath allow spurious
//! wakeups, and [`Condvar::wait_for`] returns on its timeout with nothing
//! having happened. Every caller therefore re-checks its own predicate in a
//! loop — this type reports no reason for a return, deliberately, because a
//! caller that branched on one would be trusting the hint.

use core::time::Duration;

use super::mutex::MutexGuard;
use super::sys::RawCondvar;

/// A parking spot for threads waiting on a condition another thread will make
/// true under the same mutex.
pub struct Condvar {
    raw: RawCondvar,
}

impl Condvar {
    /// A condition variable nobody is waiting on.
    pub const fn new() -> Self {
        Self {
            raw: RawCondvar::new(),
        }
    }

    /// Release `guard`'s mutex and park until notified.
    ///
    /// May return without a notification. The caller re-checks.
    pub fn wait<T: ?Sized>(&self, guard: &mut MutexGuard<'_, T>) {
        self.park(guard, None);
    }

    /// Release `guard`'s mutex and park until notified or `timeout` elapses.
    ///
    /// Reports nothing about which of the two happened: see the module
    /// header — the caller re-checks its predicate either way.
    pub fn wait_for<T: ?Sized>(&self, guard: &mut MutexGuard<'_, T>, timeout: Duration) {
        self.park(guard, Some(timeout));
    }

    fn park<T: ?Sized>(&self, guard: &mut MutexGuard<'_, T>, timeout: Option<Duration>) {
        let raw_mutex = guard.owner().raw();
        // SAFETY: `guard` exists, which is the proof that this thread holds
        // the mutex the wait is about to release and retake.
        unsafe { self.raw.wait(raw_mutex, timeout) };
    }

    /// Wake one parked waiter, if there is one.
    pub fn notify_one(&self) {
        self.raw.notify_one();
    }

    /// Wake every parked waiter.
    pub fn notify_all(&self) {
        self.raw.notify_all();
    }
}

impl Default for Condvar {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread::{self, JoinHandle};
    use std::time::Instant;

    use super::super::Mutex;
    use super::*;

    /// How long a released waiter is given before the test calls it stranded.
    /// Generous: the assertion is that the notify arrives at all, not when.
    const RELEASE_DEADLINE: Duration = Duration::from_secs(5);

    /// A mutex-guarded flag and the variable that announces it changed —
    /// the shape both round-trip tests wait on.
    struct Latch {
        set: Mutex<bool>,
        changed: Condvar,
    }

    impl Latch {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                set: Mutex::new(false),
                changed: Condvar::new(),
            })
        }

        /// Park until the flag is set. Unbounded, so a notify that never
        /// arrives leaves this thread parked and [`joined_within`] reports it.
        fn park(self: &Arc<Self>) {
            let mut set = self.set.lock();
            while !*set {
                self.changed.wait(&mut set);
            }
        }

        fn raise(&self) {
            let mut set = self.set.lock();
            *set = true;
        }
    }

    /// Wait for `waiter` to finish, up to [`RELEASE_DEADLINE`].
    ///
    /// Polling rather than `join`: a condition variable whose notify does not
    /// reach a parked thread strands it forever, and a bare `join` would turn
    /// that into a hung test run instead of a red one.
    fn joined_within(waiter: &JoinHandle<()>) -> bool {
        let start = Instant::now();
        while start.elapsed() < RELEASE_DEADLINE {
            if waiter.is_finished() {
                return true;
            }
            thread::yield_now();
        }
        false
    }

    /// The round trip the offload pool depends on: a waiter parked on an
    /// unsatisfied predicate is released by the notifier, not by a timeout.
    #[test]
    fn test_condvar_a_notify_releases_a_parked_waiter() {
        let latch = Latch::new();
        let waiter = {
            let latch = Arc::clone(&latch);
            thread::spawn(move || latch.park())
        };

        // Give the waiter time to reach the park, so this exercises the
        // "already parked" case rather than a notify nobody was waiting for.
        thread::sleep(Duration::from_millis(20));
        latch.raise();
        latch.changed.notify_one();

        assert!(
            joined_within(&waiter),
            "the parked waiter was never released by the notify"
        );
        waiter.join().expect("the waiter completes");
    }

    /// `notify_all` releases every waiter, not one — the shape
    /// `wait_for_completion` broadcasts to.
    #[test]
    fn test_condvar_notify_all_releases_every_waiter() {
        let latch = Latch::new();
        let waiters: Vec<_> = (0..4)
            .map(|_| {
                let latch = Arc::clone(&latch);
                thread::spawn(move || latch.park())
            })
            .collect();

        thread::sleep(Duration::from_millis(20));
        latch.raise();
        latch.changed.notify_all();

        for w in &waiters {
            assert!(joined_within(w), "the broadcast left a waiter parked");
        }
        for w in waiters {
            w.join().expect("every waiter completes");
        }
    }

    /// A wait nobody ever notifies returns on its timeout rather than
    /// hanging, and it holds the mutex again when it does.
    #[test]
    fn test_condvar_wait_for_returns_on_its_timeout() {
        let state = Mutex::new(0u32);
        let never = Condvar::new();
        let start = Instant::now();
        let mut guard = state.lock();
        never.wait_for(&mut guard, Duration::from_millis(30));
        assert!(start.elapsed() >= Duration::from_millis(20));
        // The mutex is held again: writing through the guard would be a data
        // race if the wait had not retaken it.
        *guard = 1;
        assert_eq!(*guard, 1);
    }
}
