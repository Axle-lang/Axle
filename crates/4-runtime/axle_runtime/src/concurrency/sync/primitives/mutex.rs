//! The mutex the runtime locks with, and the guard that releases it.
//!
//! Entry: [`Mutex::new`] is `const`, so an instance may be a `static` and needs
//! no first-use gate. Exit: [`Mutex::lock`] always returns a guard — there is
//! no poisoning and no `Result`, because a thread that panics under this lock
//! cannot be recovered from by an Axle program anyway, and a `Result` at every
//! call site would only be discarded.
//!
//! Not re-entrant, and released by the thread that took it. `crate::mutex`
//! layers `synchronized`'s re-entrance on top of [`RawMutex`] rather than
//! asking for it here, so the uncontended path stays one atomic exchange.

use core::cell::UnsafeCell;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};

pub use super::sys::RawMutex;

/// A value only one thread reaches at a time.
pub struct Mutex<T: ?Sized> {
    raw: RawMutex,
    value: UnsafeCell<T>,
}

// SAFETY: the lock is what makes `&Mutex<T>` usable from several threads, and
// it hands out `&mut T` to one of them at a time — which is exactly `T: Send`.
unsafe impl<T: ?Sized + Send> Send for Mutex<T> {}
// SAFETY: a shared reference reaches `T` only through a guard, and the lock
// admits one guard at a time, so no two threads hold `&mut T` together.
unsafe impl<T: ?Sized + Send> Sync for Mutex<T> {}

impl<T> Mutex<T> {
    /// An unlocked mutex holding `value`.
    pub const fn new(value: T) -> Self {
        Self {
            raw: RawMutex::new(),
            value: UnsafeCell::new(value),
        }
    }
}

impl<T: ?Sized> Mutex<T> {
    /// Take the lock, blocking until it is free.
    pub fn lock(&self) -> MutexGuard<'_, T> {
        self.raw.lock();
        MutexGuard {
            lock: self,
            _not_send: PhantomData,
        }
    }

    /// Reach the value without locking.
    ///
    /// `&mut self` proves no other reference exists, so there is nobody to
    /// serialise against.
    pub fn get_mut(&mut self) -> &mut T {
        self.value.get_mut()
    }

    /// The raw lock, for [`super::Condvar`] to release and retake.
    pub(super) fn raw(&self) -> &RawMutex {
        &self.raw
    }
}

/// Exclusive access to a [`Mutex`]'s value, released when it is dropped.
///
/// Deliberately `!Send`: the platform locks underneath require the releasing
/// thread to be the acquiring one, so a guard that crossed a thread boundary
/// would unlock from the wrong thread.
pub struct MutexGuard<'a, T: ?Sized> {
    lock: &'a Mutex<T>,
    _not_send: PhantomData<*const ()>,
}

impl<'a, T: ?Sized> MutexGuard<'a, T> {
    /// The mutex this guard holds — [`super::Condvar`] needs it to park.
    pub(super) fn owner(&self) -> &'a Mutex<T> {
        self.lock
    }
}

impl<T: ?Sized> Deref for MutexGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: this guard's existence is the proof that no other thread
        // holds the lock, and the borrow it hands out ends with the guard.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T: ?Sized> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as in `deref`, and `&mut self` keeps this the only live
        // borrow through the guard.
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T: ?Sized> Drop for MutexGuard<'_, T> {
    fn drop(&mut self) {
        // SAFETY: the guard was produced by `lock` on this thread and is
        // `!Send`, so this is the thread that holds the lock.
        unsafe { self.lock.raw.unlock() };
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::{hint, thread};

    use super::*;

    /// The property the whole type exists for: increments under the lock are
    /// not lost. A broken lock loses some, and the count says so.
    #[test]
    fn test_mutex_concurrent_increments_lose_nothing() {
        const THREADS: usize = 8;
        const PER_THREAD: usize = 5_000;

        let counter = Arc::new(Mutex::new(0usize));
        let handles: Vec<_> = (0..THREADS)
            .map(|_| {
                let c = Arc::clone(&counter);
                thread::spawn(move || {
                    for _ in 0..PER_THREAD {
                        // Read, pause, write — a read-modify-write wide
                        // enough that an absent lock loses counts instead of
                        // finishing before a sibling can interleave.
                        let mut held = c.lock();
                        let seen = *held;
                        hint::spin_loop();
                        *held = seen + 1;
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("worker completes");
        }
        assert_eq!(*counter.lock(), THREADS * PER_THREAD);
    }

    /// Exclusion, observed rather than inferred: a second thread must not be
    /// inside the critical section while the first one is.
    #[test]
    fn test_mutex_excludes_a_second_holder() {
        let inside = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let lock = Arc::new(Mutex::new(()));

        let handles: Vec<_> = (0..4)
            .map(|_| {
                let (inside, peak, lock) =
                    (Arc::clone(&inside), Arc::clone(&peak), Arc::clone(&lock));
                thread::spawn(move || {
                    for _ in 0..5_000 {
                        let _g = lock.lock();
                        let now = inside.fetch_add(1, Ordering::AcqRel) + 1;
                        peak.fetch_max(now, Ordering::AcqRel);
                        inside.fetch_sub(1, Ordering::AcqRel);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("worker completes");
        }
        assert_eq!(
            peak.load(Ordering::Acquire),
            1,
            "two threads were inside the critical section at once"
        );
    }

    /// A lock left free by the previous holder is takeable again — the
    /// failure a missing `unlock` produces is a hang, so the assertion is
    /// that this test returns at all.
    #[test]
    fn test_mutex_relocks_after_its_guard_is_dropped() {
        let lock = Mutex::new(1u8);
        {
            let mut g = lock.lock();
            *g = 2;
        }
        assert_eq!(*lock.lock(), 2);
    }

    /// `get_mut` reaches the value with no lock at all, which is what
    /// `OffloadSlot`'s teardown relies on.
    #[test]
    fn test_mutex_get_mut_reaches_the_value_without_locking() {
        let mut lock = Mutex::new(vec![1, 2, 3]);
        lock.get_mut().push(4);
        assert_eq!(*lock.lock(), vec![1, 2, 3, 4]);
    }
}
