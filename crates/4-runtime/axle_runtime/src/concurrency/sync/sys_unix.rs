//! Unix seam of [`crate::sync`] — the three raw locks, on a futex.
//!
//! Entry: every type here is `const`-constructible from plain atomics, so a
//! caller can hold one in a `static` with no first-use gate. Exit: a lock is
//! taken and released by the same thread, and none of them is re-entrant.
//!
//! The whole seam rests on one primitive — park a thread on a word until
//! someone changes it — and the kernel entry point for that is `futex(2)`.
//! Building the mutex, the reader/writer lock and the condition variable on it
//! keeps each of them four bytes wide and constant-initialised, which is what
//! lets the registries above live in `static`s. A lock that needed lazy
//! construction would need a `Once`, and a `Once` is a `std` edge out of the
//! object that carries this crate's `extern "C"` entry points — an edge the
//! linker follows into `std` in every program the compiler produces.
//!
//! `futex` is a Linux call. A unix that is not Linux gets the same primitive
//! with a bounded nap in place of the park: correct, because every waiter here
//! re-checks its own condition in a loop and treats a wake as a hint, but it
//! trades a syscall-free sleep for periodic polling. That fallback is the only
//! `cfg` inside this seam, and it sits on the two primitive functions rather
//! than spreading through the locks built on them.

use core::time::Duration;
use std::sync::atomic::{AtomicU32, Ordering};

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
                // Someone is already parked: spinning past this only delays
                // joining them.
                CONTENDED => break,
                _ => std::hint::spin_loop(),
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
}

impl RawRwLock {
    /// A free lock.
    pub const fn new() -> Self {
        Self {
            state: AtomicU32::new(0),
            writers_waiting: AtomicU32::new(0),
        }
    }

    /// Take the lock for reading, blocking while a writer holds it **or waits
    /// for it**.
    pub fn lock_shared(&self) {
        loop {
            // Yield to a writer that is already queued. A reader that joined
            // here would extend the very count the writer is waiting to see
            // reach zero.
            // Park on the word whose change ends the wait, carrying the value
            // just read as the expected one. Waiting on `state` instead was a
            // permanent park: a writer that took and released the lock between
            // the two loads leaves `writers_waiting` at 0 and `state` at 0, and
            // its wake — which goes to `state` — arrives before this thread is
            // parked. The reader then parks on `state == 0` with the lock
            // entirely free and nothing left to touch that word.
            //
            // Same word, same value: if the writer's `fetch_sub` lands between
            // this load and the wait, the futex returns immediately rather than
            // parking, and the loop re-reads.
            let waiting = self.writers_waiting.load(Ordering::Acquire);
            if waiting != 0 {
                futex::wait(&self.writers_waiting, waiting, None);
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

    /// Take a read hold if no writer holds the lock right now.
    ///
    /// Loops only on a lost race with another *reader*, never on a writer: a
    /// writer is what makes the answer `false`, and retrying against one would
    /// be the blocking wait this call exists to avoid.
    pub fn try_lock_shared(&self) -> bool {
        let mut seen = self.state.load(Ordering::Relaxed);
        loop {
            // One below the sentinel, so a reader count can never be read as
            // a writer — the bound `lock_shared` keeps.
            if seen >= WRITE_LOCKED - 1 {
                return false;
            }
            match self.state.compare_exchange_weak(
                seen,
                seen + 1,
                Ordering::Acquire,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(actual) => seen = actual,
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
    pub fn lock_exclusive(&self) {
        self.writers_waiting.fetch_add(1, Ordering::Release);
        loop {
            if self
                .state
                .compare_exchange_weak(0, WRITE_LOCKED, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                // Readers park on this word while it is non-zero (see
                // `lock_shared`), so the last writer to leave the queue must
                // wake it. `unlock_exclusive`'s wake goes to `state` and does
                // not reach them.
                if self.writers_waiting.fetch_sub(1, Ordering::Release) == 1 {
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

    /// Take a write hold if nobody holds the lock right now.
    pub fn try_lock_exclusive(&self) -> bool {
        self.state
            .compare_exchange(0, WRITE_LOCKED, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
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

/// Park on a word, and wake what is parked on one.
mod futex {
    #[cfg(not(target_os = "linux"))]
    use super::Ordering;
    use super::{AtomicU32, Duration};

    /// `FUTEX_WAIT` — park while the word still reads the expected value. A
    /// `linux/futex.h` opcode, not a tunable.
    #[cfg(target_os = "linux")]
    const OP_WAIT: libc::c_int = 0;
    /// `FUTEX_WAKE` — release up to `count` parked threads.
    #[cfg(target_os = "linux")]
    const OP_WAKE: libc::c_int = 1;
    /// `FUTEX_PRIVATE_FLAG` — the word is never shared between processes, so
    /// the kernel may key the wait queue on the address alone.
    #[cfg(target_os = "linux")]
    const PRIVATE: libc::c_int = 128;

    /// How long a wait naps on a unix without `futex`. Short enough that a
    /// missed wake costs bounded latency, long enough not to be a spin.
    #[cfg(not(target_os = "linux"))]
    const FALLBACK_NAP: Duration = Duration::from_micros(200);

    /// Park until the word stops reading `expected`, someone wakes it, or
    /// `timeout` elapses. Returns on a spurious wake too — every caller
    /// re-checks.
    #[cfg(target_os = "linux")]
    pub fn wait(word: &AtomicU32, expected: u32, timeout: Option<Duration>) {
        let spec = timeout.map(|d| libc::timespec {
            tv_sec: d.as_secs().min(libc::time_t::MAX as u64) as libc::time_t,
            tv_nsec: libc::c_long::from(d.subsec_nanos() as i32),
        });
        let spec_ptr = spec
            .as_ref()
            .map_or(std::ptr::null(), |s| s as *const libc::timespec);
        // SAFETY: `word` is a live `AtomicU32` for the call's duration and
        // `spec_ptr` is either null or borrowed from `spec`, which outlives
        // the call. The kernel only reads the word; every refusal (EAGAIN
        // because the word already moved, EINTR, ETIMEDOUT) is answered by
        // the caller's own re-check.
        unsafe {
            libc::syscall(
                libc::SYS_futex,
                std::ptr::from_ref(word),
                OP_WAIT | PRIVATE,
                expected,
                spec_ptr,
            );
        }
    }

    /// Release up to `count` threads parked on `word`.
    #[cfg(target_os = "linux")]
    pub fn wake(word: &AtomicU32, count: i32) {
        // SAFETY: `word` is a live `AtomicU32` for the call's duration; the
        // kernel only reads its address, and waking nothing is not an error.
        unsafe {
            libc::syscall(
                libc::SYS_futex,
                std::ptr::from_ref(word),
                OP_WAKE | PRIVATE,
                count,
            );
        }
    }

    /// Nap instead of parking. Correct because a waiter re-checks its own
    /// condition; the cost is that an idle waiter wakes periodically.
    #[cfg(not(target_os = "linux"))]
    pub fn wait(word: &AtomicU32, expected: u32, timeout: Option<Duration>) {
        if word.load(Ordering::Relaxed) != expected {
            return;
        }
        let nap = timeout.map_or(FALLBACK_NAP, |t| t.min(FALLBACK_NAP));
        let spec = libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::c_long::from(nap.subsec_nanos() as i32),
        };
        // SAFETY: `spec` is a live, fully initialised `timespec` for the
        // call's duration, and the remainder pointer is null, which the call
        // documents as "discard the unslept time".
        unsafe { libc::nanosleep(&spec, std::ptr::null_mut()) };
    }

    /// Nothing is parked in the fallback, so there is nothing to release — a
    /// napping waiter finds the new value on its next look.
    #[cfg(not(target_os = "linux"))]
    pub fn wake(_word: &AtomicU32, _count: i32) {}
}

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
