//! Unix seam of [`crate::sync`] — the three raw locks, on a futex.
//!
//! Entry: every type here is `const`-constructible from plain atomics, so a
//! caller can hold one in a `static` with no first-use gate. Exit: a lock is
//! taken and released by the same thread, and none of them is re-entrant.
//!
//! The seam rests on one primitive, parking a thread on a word until someone
//! changes it: `futex(2)`. It keeps each lock four bytes wide and
//! constant-initialised (see [`crate::sync`]).
//!
//! `futex` is a Linux call. Another unix gets the same primitive with a bounded
//! nap in place of the park: correct because every waiter re-checks its
//! condition in a loop and treats a wake as a hint, at the price of periodic
//! polling. That fallback is the only `cfg` in this seam and stays inside the
//! [`futex`] submodule, so the three locks are written once for every unix.

use core::hint;
use core::sync::atomic::{AtomicU32, Ordering};
use core::time::Duration;

/// Spins before a contended [`RawMutex`] parks. A lock held for a few
/// instructions is released before the syscall would have returned, so the
/// park is the more expensive answer for a short critical section; past this
/// count the holder is assumed to be doing real work.
const MUTEX_SPINS: u32 = 100;

/// `RawMutex::state`: free.
const UNLOCKED: u32 = 0;
/// `RawMutex::state`: held, and no thread is known to be parked on it.
const LOCKED: u32 = 1;
/// `RawMutex::state`: held, and a thread may be parked — the unlock must wake.
const CONTENDED: u32 = 2;

/// `RawRwLock::state` while a writer holds it. Distinct from every reader
/// count, which is why the count saturates one below it.
const WRITE_LOCKED: u32 = u32::MAX;

/// A mutually exclusive lock over nothing — the mechanism [`super::Mutex`]
/// wraps around a value.
pub struct RawMutex {
    state: AtomicU32,
}

impl RawMutex {
    /// A free lock.
    pub const fn new() -> Self {
        Self {
            state: AtomicU32::new(UNLOCKED),
        }
    }

    /// Take the lock, blocking until it is free.
    pub fn lock(&self) {
        if self
            .state
            .compare_exchange(UNLOCKED, LOCKED, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            self.lock_contended();
        }
    }

    /// Take the lock if it is free right now, answering whether it was taken.
    ///
    /// Never blocks and never spins: a caller that wanted to wait would have
    /// called [`RawMutex::lock`], and the whole value of this answer is that
    /// it is immediate.
    pub fn try_lock(&self) -> bool {
        self.state
            .compare_exchange(UNLOCKED, LOCKED, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
    }

    /// Release the lock.
    ///
    /// # Safety
    /// The calling thread must hold this lock.
    pub unsafe fn unlock(&self) {
        if self.state.swap(UNLOCKED, Ordering::Release) == CONTENDED {
            futex::wake(&self.state, 1);
        }
    }

    #[cold]
    fn lock_contended(&self) {
        for _ in 0..MUTEX_SPINS {
            match self.state.load(Ordering::Relaxed) {
                UNLOCKED => {
                    if self
                        .state
                        .compare_exchange_weak(
                            UNLOCKED,
                            LOCKED,
                            Ordering::Acquire,
                            Ordering::Relaxed,
                        )
                        .is_ok()
                    {
                        return;
                    }
                }
                // Someone parked on `CONTENDED` already: spinning past it only
                // delays joining them.
                // The holder has not released and nobody is parked.
                LOCKED => hint::spin_loop(),
                // `CONTENDED`, and any word the mutex never stores: parking
                // is the direction that cannot spin forever.
                _ => break,
            }
        }
        // Claim the lock and mark it contended in one step, so whoever unlocks
        // next sees `CONTENDED` and wakes this thread. Swapping rather than
        // comparing is what makes the mark survive a race with another waiter
        // — the resulting wake is redundant, never missed.
        while self.state.swap(CONTENDED, Ordering::Acquire) != UNLOCKED {
            futex::wait(&self.state, CONTENDED, None);
        }
    }
}

/// A reader/writer lock over nothing — the mechanism [`super::RwLock`] wraps
/// around a value, and the one the language's `ReadWriteLock` is.
///
/// **A waiting writer stops admitting readers.** Without that, overlapping
/// readers hold the count above zero forever and a writer never acquires: a
/// lock whose documented use is "read often, write rarely" would starve the
/// rare write indefinitely. The Windows arm is an `SRWLOCK`, which queues its
/// acquirers, so this is also what keeps the two platforms answering alike.
pub struct RawRwLock {
    /// [`WRITE_LOCKED`] while a writer holds it, otherwise the number of
    /// readers that do.
    state: AtomicU32,
    /// Writers blocked in [`RawRwLock::lock_exclusive`]. Read by
    /// [`RawRwLock::lock_shared`], which waits rather than joining the readers
    /// while it is non-zero — the whole of the fairness above.
    writers_waiting: AtomicU32,
    /// Readers parked on [`Self::writers_waiting`] right now, so the writer
    /// that clears that count skips its `FUTEX_WAKE` when nobody listens —
    /// otherwise every uncontended write acquire would pay one.
    readers_parked: AtomicU32,
}

impl RawRwLock {
    /// A free lock.
    pub const fn new() -> Self {
        Self {
            state: AtomicU32::new(0),
            writers_waiting: AtomicU32::new(0),
            readers_parked: AtomicU32::new(0),
        }
    }

    /// Take the lock for reading, blocking while a writer holds it **or waits
    /// for it**.
    ///
    /// The park below is on `writers_waiting`, not `state`: the writer's wake
    /// goes to `state`, and a writer taking and releasing the lock between this
    /// thread's two loads leaves both words at zero with the wake already sent,
    /// so a park on `state` would be permanent. `writers_waiting` is re-read as
    /// the expected value, so a `fetch_sub` landing between the load and the
    /// wait makes the futex return instead of park — the wake cannot be missed.
    /// `SeqCst` on both sides: with weaker orderings each thread may see its own
    /// store after the other's load, and both conclude there is nobody to talk to.
    pub fn lock_shared(&self) {
        loop {
            // Yield to a queued writer rather than extend the count it waits on.
            self.readers_parked.fetch_add(1, Ordering::SeqCst);
            let waiting = self.writers_waiting.load(Ordering::SeqCst);
            if waiting != 0 {
                futex::wait(&self.writers_waiting, waiting, None);
            }
            self.readers_parked.fetch_sub(1, Ordering::SeqCst);
            if waiting != 0 {
                continue;
            }
            let seen = self.state.load(Ordering::Relaxed);
            // One below the sentinel, so a reader count can never be read as
            // a writer.
            if seen < WRITE_LOCKED - 1 {
                if self
                    .state
                    .compare_exchange_weak(seen, seen + 1, Ordering::Acquire, Ordering::Relaxed)
                    .is_ok()
                {
                    return;
                }
            } else {
                futex::wait(&self.state, seen, None);
            }
        }
    }

    /// Release a read hold.
    ///
    /// # Safety
    /// The calling thread must hold this lock for reading.
    pub unsafe fn unlock_shared(&self) {
        // Only the last reader out can unblock a writer, and a writer is the
        // only thing that waits on a reader count.
        if self.state.fetch_sub(1, Ordering::Release) == 1 {
            futex::wake(&self.state, i32::MAX);
        }
    }

    /// Take the lock for writing, blocking until nobody holds it.
    ///
    /// Announces itself first: while this count is non-zero no new reader is
    /// admitted, so the readers already holding drain and the wait terminates.
    ///
    /// The announce is `Release`, not `SeqCst`: a reader that misses it only
    /// skips yielding, which costs fairness and not exclusion. The park/wake
    /// handshake that must not lose a wake is the `SeqCst` decrement and
    /// `readers_parked` load below, paired with the reader's `SeqCst` pair.
    pub fn lock_exclusive(&self) {
        self.writers_waiting.fetch_add(1, Ordering::Release);
        loop {
            if self
                .state
                .compare_exchange_weak(0, WRITE_LOCKED, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                // Readers park on this word, which `unlock_exclusive`'s wake
                // does not reach; wake them only if one is parked.
                if self.writers_waiting.fetch_sub(1, Ordering::SeqCst) == 1
                    && self.readers_parked.load(Ordering::SeqCst) != 0
                {
                    futex::wake(&self.writers_waiting, i32::MAX);
                }
                return;
            }
            let seen = self.state.load(Ordering::Relaxed);
            if seen != 0 {
                futex::wait(&self.state, seen, None);
            }
        }
    }

    /// Release a write hold.
    ///
    /// # Safety
    /// The calling thread must hold this lock for writing.
    pub unsafe fn unlock_exclusive(&self) {
        self.state.store(0, Ordering::Release);
        // Every reader that queued behind the writer may now proceed, so wake
        // all of them rather than handing the lock to one.
        futex::wake(&self.state, i32::MAX);
    }
}

/// A condition variable over nothing — the mechanism [`super::Condvar`] pairs
/// with a [`RawMutex`].
///
/// The word waiters park on is a notification counter, not a predicate: a
/// waiter reads it while it still holds the mutex, so a notification landing
/// between that read and the park changes the word and the park returns at
/// once. That is what makes a wake impossible to lose, and also why a wake is
/// only ever a hint — callers re-check their own condition.
pub struct RawCondvar {
    notifications: AtomicU32,
}

impl RawCondvar {
    /// A condition variable nobody is waiting on.
    pub const fn new() -> Self {
        Self {
            notifications: AtomicU32::new(0),
        }
    }

    /// Release `mutex`, park, and retake it. `timeout` caps the park.
    ///
    /// # Safety
    /// The calling thread must hold `mutex`.
    pub unsafe fn wait(&self, mutex: &RawMutex, timeout: Option<Duration>) {
        let seen = self.notifications.load(Ordering::Relaxed);
        // SAFETY: forwarded from this function's own contract — the caller
        // holds `mutex`.
        unsafe { mutex.unlock() };
        futex::wait(&self.notifications, seen, timeout);
        mutex.lock();
    }

    /// Wake one waiter, if any is parked.
    pub fn notify_one(&self) {
        self.notifications.fetch_add(1, Ordering::Relaxed);
        futex::wake(&self.notifications, 1);
    }

    /// Wake every waiter parked on this variable.
    pub fn notify_all(&self) {
        self.notifications.fetch_add(1, Ordering::Relaxed);
        futex::wake(&self.notifications, i32::MAX);
    }
}

#[path = "unix_futex.rs"]
mod futex;

impl Default for RawMutex {
    fn default() -> Self {
        Self::new()
    }
}

impl Default for RawRwLock {
    fn default() -> Self {
        Self::new()
    }
}

impl Default for RawCondvar {
    fn default() -> Self {
        Self::new()
    }
}
