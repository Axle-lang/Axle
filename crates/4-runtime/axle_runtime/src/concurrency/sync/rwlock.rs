//! The reader/writer lock the exception-class registry is built on.
//!
//! Entry: [`RwLock::new`] is `const`, so the registry is a `static` with no
//! first-use gate. Exit: both [`RwLock::read`] and [`RwLock::write`] always
//! return a guard — no poisoning, no `Result`, for the reason
//! [`super::mutex`] gives.
//!
//! The pattern it is shaped for is read-heavy and write-once: a compiled
//! program registers its classes in `main`'s prologue and reads the table on
//! every native throw thereafter. Readers are therefore admitted freely, and
//! a writer waits for them.

use std::cell::UnsafeCell;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

use super::sys::RawRwLock;

/// A value many threads may read at once and one may write.
pub struct RwLock<T: ?Sized> {
    raw: RawRwLock,
    value: UnsafeCell<T>,
}

// SAFETY: the lock hands out `&T` to several threads and `&mut T` to one, so
// it needs `T` to be shareable as well as sendable.
unsafe impl<T: ?Sized + Send> Send for RwLock<T> {}
// SAFETY: as above.
unsafe impl<T: ?Sized + Send + Sync> Sync for RwLock<T> {}

impl<T> RwLock<T> {
    /// An unlocked lock holding `value`.
    pub const fn new(value: T) -> Self {
        Self {
            raw: RawRwLock::new(),
            value: UnsafeCell::new(value),
        }
    }
}

impl<T: ?Sized> RwLock<T> {
    /// Take the lock for reading, blocking while a writer holds it.
    pub fn read(&self) -> RwLockReadGuard<'_, T> {
        self.raw.lock_shared();
        RwLockReadGuard {
            lock: self,
            _not_send: PhantomData,
        }
    }

    /// Take the lock for writing, blocking until nobody holds it.
    pub fn write(&self) -> RwLockWriteGuard<'_, T> {
        self.raw.lock_exclusive();
        RwLockWriteGuard {
            lock: self,
            _not_send: PhantomData,
        }
    }
}

/// Shared access to an [`RwLock`]'s value, released when it is dropped.
///
/// `!Send` for the reason [`super::MutexGuard`] is: the platform locks
/// underneath require the releasing thread to be the acquiring one.
pub struct RwLockReadGuard<'a, T: ?Sized> {
    lock: &'a RwLock<T>,
    _not_send: PhantomData<*const ()>,
}

impl<T: ?Sized> Deref for RwLockReadGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: this guard's existence is the proof that no writer holds
        // the lock, and the borrow it hands out ends with the guard.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T: ?Sized> Drop for RwLockReadGuard<'_, T> {
    fn drop(&mut self) {
        // SAFETY: the guard was produced by `read` on this thread and is
        // `!Send`, so this is the thread that holds the read.
        unsafe { self.lock.raw.unlock_shared() };
    }
}

/// Exclusive access to an [`RwLock`]'s value, released when it is dropped.
pub struct RwLockWriteGuard<'a, T: ?Sized> {
    lock: &'a RwLock<T>,
    _not_send: PhantomData<*const ()>,
}

impl<T: ?Sized> Deref for RwLockWriteGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: this guard's existence is the proof that nobody else holds
        // the lock, and the borrow it hands out ends with the guard.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T: ?Sized> DerefMut for RwLockWriteGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as in `deref`, and `&mut self` keeps this the only live
        // borrow through the guard.
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T: ?Sized> Drop for RwLockWriteGuard<'_, T> {
    fn drop(&mut self) {
        // SAFETY: the guard was produced by `write` on this thread and is
        // `!Send`, so this is the thread that holds the write.
        unsafe { self.lock.raw.unlock_exclusive() };
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::thread::JoinHandle;

    use super::*;

    /// Writers under contention must not lose an insertion, and readers
    /// running alongside must never observe a half-written table.
    #[test]
    fn test_rwlock_concurrent_writers_lose_no_entry() {
        const WRITERS: u32 = 4;
        const PER_WRITER: u32 = 2_000;

        let table = Arc::new(RwLock::new(HashMap::<u32, u32>::new()));
        let stop = Arc::new(AtomicBool::new(false));

        let reader = {
            let table = Arc::clone(&table);
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    // Every entry a reader can see must be the one its writer
                    // put there — a torn read shows up as a mismatched pair.
                    for (k, v) in table.read().iter() {
                        assert_eq!(*v, k.wrapping_mul(2));
                    }
                }
            })
        };

        let writers: Vec<_> = (0..WRITERS)
            .map(|w| {
                let table = Arc::clone(&table);
                thread::spawn(move || {
                    for i in 0..PER_WRITER {
                        let key = w * PER_WRITER + i;
                        table.write().insert(key, key.wrapping_mul(2));
                    }
                })
            })
            .collect();
        for h in writers {
            h.join().expect("writer completes");
        }
        stop.store(true, Ordering::Release);
        reader.join().expect("reader completes");

        assert_eq!(table.read().len() as u32, WRITERS * PER_WRITER);
    }

    /// Several readers hold the lock at the same time — the property that
    /// separates this from a plain mutex.
    #[test]
    fn test_rwlock_admits_several_readers_at_once() {
        let lock = RwLock::new(7u32);
        let first = lock.read();
        let second = lock.read();
        assert_eq!(*first, 7);
        assert_eq!(*second, 7);
    }

    /// A write is visible to the next read, and the write guard releases —
    /// a lock that failed to would hang here rather than assert.
    #[test]
    fn test_rwlock_a_write_is_visible_to_the_next_read() {
        let lock = RwLock::new(0u32);
        *lock.write() = 42;
        assert_eq!(*lock.read(), 42);
    }

    /// A reader that arrives **after** a writer has queued waits behind it.
    ///
    /// This is the whole of writer fairness, and it is tested directly rather
    /// than by hoping a reader storm starves a writer: an unfair lock admits
    /// the late reader at once, a fair one makes it wait for the write to pass.
    /// The shape the language's `ReadWriteLock` documents — read often, write
    /// rarely — is exactly the one an unfair lock starves.
    ///
    /// Every wait is bounded: a lock that never releases must make this
    /// **fail**, and a bare join would hang the run instead.
    #[test]
    fn test_rwlock_a_reader_arriving_after_a_writer_waits_behind_it() {
        use std::time::{Duration, Instant};

        /// Long enough that a lock which was going to admit the late reader
        /// has done so; short enough to keep a failing run quick.
        const SETTLE: Duration = Duration::from_millis(100);
        const DEADLINE: Duration = Duration::from_secs(5);

        fn finished_within(h: &JoinHandle<()>, d: Duration) -> bool {
            let start = Instant::now();
            while start.elapsed() < d {
                if h.is_finished() {
                    return true;
                }
                std::thread::yield_now();
            }
            false
        }

        let lock: &'static RwLock<u32> = Box::leak(Box::new(RwLock::new(0)));
        let held = lock.read();

        // The writer queues behind the read hold and blocks.
        let writer = std::thread::spawn(move || {
            *lock.write() = 1;
        });
        assert!(
            !finished_within(&writer, SETTLE),
            "a writer acquired while a read hold was live"
        );

        // The late reader must now wait for the writer, not slip past it.
        let late = std::thread::spawn(move || {
            let _ = *lock.read();
        });
        assert!(
            !finished_within(&late, SETTLE),
            "a reader was admitted while a writer waited — that is the starvation"
        );

        drop(held);
        assert!(
            finished_within(&writer, DEADLINE),
            "the writer never acquired once the read hold was released"
        );
        assert!(
            finished_within(&late, DEADLINE),
            "the late reader never acquired once the write passed"
        );
        writer.join().expect("the writer thread");
        late.join().expect("the late reader thread");
        assert_eq!(*lock.read(), 1);
    }

    /// Readers and writers cycling against each other until every one of them
    /// has finished, under a deadline.
    ///
    /// The window this guards is narrow and needs a specific interleaving: a
    /// reader that has observed a queued writer, and a writer that then takes
    /// the lock, releases it and leaves the queue **before** the reader parks.
    /// The reader is then asleep on a word nothing will touch again, on a lock
    /// that is free. Its neighbour above cannot reach it — it keeps a read
    /// hold live while the late reader parks, so the release always wakes it.
    ///
    /// Hammering is what finds it: every writer here is uncontended and short,
    /// so it completes the whole take/release/leave sequence inside the gap a
    /// reader leaves between observing the count and sleeping on it. One
    /// parked reader never returns, its thread never joins, and the deadline
    /// turns that into a red test rather than a run somebody has to kill.
    #[test]
    fn test_rwlock_readers_and_writers_cycling_all_finish() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        const READERS: usize = 4;
        const WRITERS: usize = 4;
        const ROUNDS: usize = 400;
        const DEADLINE: Duration = Duration::from_secs(30);

        let lock = Arc::new(RwLock::new(0u64));
        let mut handles = Vec::new();

        for _ in 0..WRITERS {
            let lock = Arc::clone(&lock);
            handles.push(std::thread::spawn(move || {
                for _ in 0..ROUNDS {
                    *lock.write() += 1;
                }
            }));
        }
        for _ in 0..READERS {
            let lock = Arc::clone(&lock);
            handles.push(std::thread::spawn(move || {
                for _ in 0..ROUNDS {
                    let _ = *lock.read();
                }
            }));
        }

        let start = Instant::now();
        loop {
            if handles.iter().all(JoinHandle::is_finished) {
                break;
            }
            assert!(
                start.elapsed() < DEADLINE,
                "a thread never finished: a reader is parked on a lock nobody will touch again"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        for h in handles {
            h.join().expect("no thread panics");
        }
        assert_eq!(*lock.read(), (WRITERS * ROUNDS) as u64);
    }
}
