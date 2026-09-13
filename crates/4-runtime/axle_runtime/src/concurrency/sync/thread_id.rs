//! A stable, non-zero identity for the calling thread.
//!
//! # Pipeline role
//!
//! What every re-entrant lock in this runtime asks to tell "the thread that
//! already holds this" from "a contender": [`super::ReentrantMutex`] and the
//! keyed registry `synchronized` is built on. One source, because two would be
//! two answers to the same question and a lock keyed on one while released
//! against the other is an exclusion silently lost.
//!
//! # Why not the platform's own id
//!
//! `std::thread::ThreadId` is opaque and its `as_u64` accessor is not stable,
//! and a raw `pthread_t` is not an integer on every target. A counter minted
//! per thread costs one thread-local read and answers the only question asked
//! of it — *is this the same thread* — which neither of the others answers
//! more cheaply.
//!
//! # Entry / exit invariants
//!
//! Entry: nothing. Exit: the same value for the life of a thread, distinct
//! from every other live thread's, and **never zero** — callers reserve `0`
//! for "no owner", and an id colliding with it would let two threads believe
//! they hold the same lock.

use core::sync::atomic::{AtomicU64, Ordering};

use crate::halt;

/// The id no thread is given, so a caller may spend it on "nobody".
pub(crate) const NO_THREAD: u64 = 0;

/// This thread's id, minted on first use and stable thereafter.
pub(crate) fn current_tid() -> u64 {
    thread_local! {
        static TID: u64 = {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            // Saturate-then-abort: a wrap past `u64::MAX` would mint
            // `NO_THREAD`, collide with the "no owner" sentinel, and let two
            // threads pretend to own the same lock. Unreachable in practice —
            // it would take one thread per nanosecond for longer than the
            // machine will run — and defensive rather than expected.
            if id == NO_THREAD {
                halt::abort();
            }
            id
        };
    }
    TID.with(|v| *v)
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::{current_tid, NO_THREAD};

    /// Stable within a thread — a lock taken under one id and released under
    /// another is an exclusion lost.
    #[test]
    fn test_the_same_thread_always_reads_the_same_id() {
        let first = current_tid();
        assert_eq!(current_tid(), first);
        assert_ne!(first, NO_THREAD, "an id collided with the no-owner value");
    }

    /// And distinct between threads, which is the whole question it answers.
    #[test]
    fn test_two_threads_read_different_ids() {
        let a = thread::spawn(current_tid).join().expect("thread a");
        let b = thread::spawn(current_tid).join().expect("thread b");
        assert_ne!(a, b, "two threads shared an identity");
        assert_ne!(a, NO_THREAD);
        assert_ne!(b, NO_THREAD);
    }
}
