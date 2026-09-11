//! A lock the thread already holding it may take again.
//!
//! # Pipeline role
//!
//! What the language's `ReentrantLock` is built on. The stdlib's natives own
//! one per handle and expose `lock` / `tryLock` / `unlock` to Axle code as
//! separate FFI calls — which is why this is a *raw* lock over nothing rather
//! than a guard over a value: a guard cannot survive the return from the call
//! that took it.
//!
//! # Entry / exit invariants
//!
//! Entry: `unlock` is called by the thread that holds the lock, once per
//! successful `lock` / `try_lock`. That pairing is the Axle `ReentrantLock`
//! contract, and this type cannot enforce it — an unlock from a thread that
//! holds nothing is refused rather than obeyed, but nothing here can make a
//! caller balance its own calls.
//!
//! Exit: the underlying [`RawMutex`] is released exactly once, by the
//! outermost unlock. An inner one only decrements.
//!
//! # Why the depth is not an atomic
//!
//! It is read and written only by the thread that owns the lock, and ownership
//! is what the [`RawMutex`] serialises. `owner` is atomic because it *is* read
//! by threads that do not hold the lock — that read is how a re-entering
//! thread tells itself from a contender.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU64, Ordering};

use super::thread_id::{current_tid, NO_THREAD};
use super::RawMutex;

/// A mutual-exclusion lock that the owning thread may re-enter.
pub struct ReentrantMutex {
    raw: RawMutex,
    /// The thread holding it, or [`NO_THREAD`].
    owner: AtomicU64,
    /// How many times the owner has taken it. Written only by the owner, so a
    /// plain cell rather than an atomic — see the module header.
    depth: UnsafeCell<u64>,
}

// SAFETY: `raw` serialises every access to `depth`, and `owner` is atomic —
// the one field a thread reads without holding the lock.
unsafe impl Send for ReentrantMutex {}
// SAFETY: as above.
unsafe impl Sync for ReentrantMutex {}

impl ReentrantMutex {
    /// A free lock.
    pub const fn new() -> Self {
        Self {
            raw: RawMutex::new(),
            owner: AtomicU64::new(NO_THREAD),
            depth: UnsafeCell::new(0),
        }
    }

    /// Take the lock, blocking unless this thread already holds it.
    pub fn lock(&self) {
        let me = current_tid();
        if self.owner.load(Ordering::Acquire) == me {
            self.bump_depth();
            return;
        }
        self.raw.lock();
        self.claim(me);
    }

    /// Take the lock if this thread can have it without waiting — which
    /// includes the case where it already holds it.
    pub fn try_lock(&self) -> bool {
        let me = current_tid();
        if self.owner.load(Ordering::Acquire) == me {
            self.bump_depth();
            return true;
        }
        if self.raw.try_lock() {
            self.claim(me);
            return true;
        }
        false
    }

    /// Release one hold. The lock itself is released by the outermost one.
    ///
    /// An unlock from a thread that does not hold the lock is **refused**, not
    /// obeyed: obeying would release a lock this thread never took and hand a
    /// contender a hold the real owner still believes it has. Answers whether
    /// the call was the owner's.
    pub fn unlock(&self) -> bool {
        if self.owner.load(Ordering::Acquire) != current_tid() {
            return false;
        }
        // SAFETY: this thread owns the lock, and the owner is the only writer
        // of `depth`.
        let depth = unsafe { &mut *self.depth.get() };
        *depth = depth.saturating_sub(1);
        if *depth == 0 {
            // Cleared before the release, so no thread can take the lock and
            // find the previous owner still named on it.
            self.owner.store(NO_THREAD, Ordering::Release);
            // SAFETY: this thread holds `raw` — it took it in `lock` or
            // `try_lock` and has not released it until now.
            unsafe { self.raw.unlock() };
        }
        true
    }

    /// Whether any thread holds the lock.
    pub fn is_locked(&self) -> bool {
        self.owner.load(Ordering::Acquire) != NO_THREAD
    }

    /// Record this thread as the owner of a hold it has just taken.
    fn claim(&self, me: u64) {
        // SAFETY: `raw` is held, so this thread is the only writer.
        unsafe { *self.depth.get() = 1 };
        self.owner.store(me, Ordering::Release);
    }

    /// One more hold for the thread that already owns it.
    fn bump_depth(&self) {
        // SAFETY: this thread owns the lock, so it is the only writer.
        let depth = unsafe { &mut *self.depth.get() };
        *depth = depth.saturating_add(1);
    }
}

impl Default for ReentrantMutex {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::ReentrantMutex;

    /// The ordinary path, and the property the type exists for: the owner may
    /// take it again without deadlocking on itself.
    #[test]
    fn test_the_owner_may_take_the_lock_again() {
        let m = ReentrantMutex::new();
        m.lock();
        m.lock();
        assert!(m.is_locked());
        assert!(m.unlock(), "the inner release is the owner's");
        assert!(m.is_locked(), "an inner unlock does not free the lock");
        assert!(m.unlock());
        assert!(!m.is_locked(), "the outermost unlock frees it");
    }

    /// `try_lock` on a lock this thread already holds succeeds — it is the
    /// same re-entrance, and answering `false` would make a recursive helper
    /// fail against its own caller.
    #[test]
    fn test_try_lock_succeeds_for_the_owner() {
        let m = ReentrantMutex::new();
        assert!(m.try_lock());
        assert!(m.try_lock(), "the owner was refused its own lock");
        assert!(m.unlock());
        assert!(m.unlock());
        assert!(!m.is_locked());
    }

    /// And fails for anyone else, without waiting.
    #[test]
    fn test_try_lock_fails_for_another_thread() {
        let m = Box::leak(Box::new(ReentrantMutex::new()));
        m.lock();
        let held: bool = thread::spawn(|| m.try_lock()).join().expect("the prober");
        assert!(!held, "a second thread took a held re-entrant lock");
        assert!(m.unlock());
        let free: bool = thread::spawn(|| m.try_lock()).join().expect("the prober");
        assert!(free, "a released lock refused the next thread");
        assert!(!m.unlock(), "and this thread no longer owns it");
    }

    /// An unlock from a thread that holds nothing is refused. Obeying it would
    /// release a lock this thread never took and hand a contender a hold the
    /// real owner still believes it has.
    #[test]
    fn test_unlock_from_a_non_owner_is_refused() {
        let m = Box::leak(Box::new(ReentrantMutex::new()));
        m.lock();
        let obeyed: bool = thread::spawn(|| m.unlock()).join().expect("the prober");
        assert!(!obeyed, "a non-owner released the lock");
        assert!(m.is_locked(), "and the owner still holds it");
        assert!(m.unlock());
    }

    /// An unlock on a free lock answers `false` rather than underflowing the
    /// depth into a lock nothing can ever release.
    #[test]
    fn test_unlock_on_a_free_lock_is_refused() {
        let m = ReentrantMutex::new();
        assert!(!m.unlock());
        assert!(!m.is_locked());
        m.lock();
        assert!(m.unlock());
        assert!(!m.unlock());
    }
}
