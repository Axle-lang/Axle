//! The single-threaded latch — whether a second OS thread may exist.
//!
//! Entry: every thread creator announces through [`mark_threads_spawned`]
//! **before** creating the thread. Exit: [`threads_spawned`] answers `true`
//! from that announcement on, and the paths that are sound only while the
//! process is provably single-threaded (`handles::with_mut` in the stdlib,
//! `process_env`'s writer) read it to know whether they may still run. [`retract_threads_spawned`] is the one clearing move, sound in
//! exactly the case [`SpawnLatch::retract`] states.

use core::sync::atomic::{AtomicBool, Ordering};

/// `true` once the process has announced an OS thread.
///
/// Set by every thread creator — `axle_thread_spawn`, the carrier registry
/// and the offload pool — *before* the thread is launched, so the fast paths
/// that read it never race a second thread. Cleared only by
/// [`SpawnLatch::retract`].
static THREADS_SPAWNED: SpawnLatch = SpawnLatch::new();

/// The single-threaded latch behind [`threads_spawned`], with the two moves
/// a thread creator makes on it — kept as a type so the protocol is tested
/// on an instance of its own, and not on the process-wide one every
/// concurrently running test shares.
struct SpawnLatch(AtomicBool);

/// What the latch held when a creator announced its thread — the fact a
/// refused spawn needs to undo the announcement soundly.
#[must_use = "a spawn the platform refuses hands this back to `retract_threads_spawned`"]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LatchBefore {
    /// No thread had ever been announced: the announcing thread was alone.
    Clear,
    /// A thread had been announced before this one.
    Set,
}

impl SpawnLatch {
    const fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    /// `Acquire` so a reader that sees `true` also sees every write made
    /// before the corresponding `spawn` (which stored the flag with
    /// `Release`).
    fn get(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    /// Set the latch, answering what it held. `AcqRel`: the `Release` half
    /// publishes the creator's writes to the thread about to observe
    /// `true`, and the `Acquire` half orders the answer against an earlier
    /// creator's store, so `Clear` is a claim about the whole process.
    fn mark(&self) -> LatchBefore {
        if self.0.swap(true, Ordering::AcqRel) {
            LatchBefore::Set
        } else {
            LatchBefore::Clear
        }
    }

    /// Undo an announcement whose thread the platform refused.
    ///
    /// Sound only when `before` is [`LatchBefore::Clear`]: every creator
    /// announces *before* creating, so a clear latch means no thread ever
    /// existed to read the `true`. When `before` is `Set`, another thread may
    /// have taken the synchronised path on its strength; the store stays.
    fn retract(&self, before: LatchBefore) {
        if before == LatchBefore::Clear {
            self.0.store(false, Ordering::Release);
        }
    }
}

/// Read the [`THREADS_SPAWNED`] latch.
pub fn threads_spawned() -> bool {
    #[cfg(test)]
    if let Some(forced) = test_override::get() {
        return forced;
    }
    THREADS_SPAWNED.get()
}

/// Latch [`THREADS_SPAWNED`] to `true`, **before** creating an OS thread. The
/// answer is what [`retract_threads_spawned`] needs should the platform refuse
/// the thread.
pub(crate) fn mark_threads_spawned() -> LatchBefore {
    THREADS_SPAWNED.mark()
}

/// Withdraw an announcement whose thread the platform refused, so a program
/// that backs off from a thread limit and stays single-threaded keeps the
/// fast paths it never left. Clears the latch only when `before` says no
/// thread had ever been announced — see [`SpawnLatch::retract`].
pub(crate) fn retract_threads_spawned(before: LatchBefore) {
    THREADS_SPAWNED.retract(before);
}

/// Per-thread override of [`threads_spawned`] for unit tests only.
///
/// `THREADS_SPAWNED` is a process-global latch that never clears, so a
/// test that depends on a specific value cannot rely on it under parallel
/// test execution (a sibling test's `spawn` flips it permanently). The
/// override is thread-local, so one test pins the value it needs on its
/// own thread without disturbing any other.
#[cfg(test)]
pub(crate) mod test_override {
    use std::cell::Cell;

    thread_local! {
        static FORCED: Cell<Option<bool>> = const { Cell::new(None) };
    }

    pub(crate) fn get() -> Option<bool> {
        FORCED.with(Cell::get)
    }

    /// RAII guard that pins `threads_spawned()` to `value` on this thread
    /// and restores the previous override on drop.
    pub(crate) struct Guard(Option<bool>);

    pub(crate) fn force(value: bool) -> Guard {
        let prev = FORCED.with(|c| c.replace(Some(value)));
        Guard(prev)
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            FORCED.with(|c| c.set(self.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first announcement finds the latch clear and sets it; a refusal
    /// that hands that answer back restores the single-threaded state.
    #[test]
    fn test_spawn_latch_retract_after_first_announcement_clears_it() {
        let latch = SpawnLatch::new();
        assert!(!latch.get());
        let before = latch.mark();
        assert_eq!(before, LatchBefore::Clear);
        assert!(latch.get());
        latch.retract(before);
        assert!(!latch.get(), "no thread ever ran: the fast paths come back");
    }

    /// A refusal after an earlier successful announcement must leave the
    /// latch set — the earlier thread may exist and may have read `true`.
    #[test]
    fn test_spawn_latch_retract_after_a_later_announcement_keeps_it_set() {
        let latch = SpawnLatch::new();
        let _ = latch.mark();
        let before = latch.mark();
        assert_eq!(before, LatchBefore::Set);
        latch.retract(before);
        assert!(latch.get(), "another thread was announced: the latch stays");
    }
}
