//! A thread-local, opt-in record of what a compilation observed.
//!
//! # Pipeline role
//!
//! Two facilities need the same thing and neither is about the other: the
//! decision journal records what each sema pass concluded and refused, and the
//! lowering attribution records which HIR node produced which SSA value. What
//! they share is the *mechanism* — a log that exists only while someone is
//! listening, on one thread, costing a thread-local read when nobody is.
//!
//! Sharing it is not tidiness. The borrow discipline below has one panic
//! hazard and one destructor subtlety, and a second hand-written copy is a
//! second place for a fix to miss: the copy in `axle_codegen` kept a panicking
//! `borrow()` after the one in `axle_hir` had been corrected. One mechanism,
//! one place to be right.
//!
//! # Cost when off
//!
//! [`Journal::record`] takes a closure and runs it only while a [`Guard`] is
//! live, so nothing is built, formatted or allocated on an ordinary
//! compilation. The check is a single thread-local read.
//!
//! # Why thread-local rather than global
//!
//! The tooling built on these logs compiles several variants of a program to
//! compare them. On two threads those runs must not interleave their records,
//! and neither log is a property of the program — so neither belongs on a value
//! the compiler clones.

use std::cell::RefCell;
use std::thread::LocalKey;

/// The slot a [`Journal`] reads and writes. Declared by each consumer with
/// `thread_local!`, because a `thread_local!` static cannot be generic.
pub type JournalSlot<T> = LocalKey<RefCell<Option<Vec<T>>>>;

/// A handle on one thread-local log of `T`.
///
/// Construct it as a `const` next to the slot it names, and hand out free
/// functions that delegate — the consumer's API stays its own vocabulary
/// (`record`, `recording`, `Recorder`) while the mechanism lives here.
pub struct Journal<T: 'static> {
    slot: &'static JournalSlot<T>,
}

impl<T: 'static> Journal<T> {
    /// Name the slot this journal reads.
    pub const fn new(slot: &'static JournalSlot<T>) -> Self {
        Journal { slot }
    }

    /// Whether this thread is recording.
    ///
    /// Never panics, including from inside a [`Journal::record`] closure: the
    /// borrow is fallible, and a slot that is already borrowed reads as "not
    /// recording" rather than aborting a debugging path.
    pub fn recording(&self) -> bool {
        self.slot
            .with(|s| s.try_borrow().is_ok_and(|slot| slot.is_some()))
    }

    /// Record a value, if this thread is recording.
    ///
    /// The closure runs *before* the log is borrowed, deliberately. Building a
    /// record is arbitrary caller code — it formats terms, and it may well ask
    /// [`Journal::recording`] whether to bother — and running it under the
    /// log's own mutable borrow would make any such call a failure on a
    /// debugging path.
    pub fn record(&self, f: impl FnOnce() -> T) {
        if !self.recording() {
            return;
        }
        self.push(f());
    }

    /// Append an already-built value, if this thread is recording. For a
    /// producer that has to do fallible work before it knows there is anything
    /// to file.
    pub fn push(&self, value: T) {
        self.slot.with(|s| {
            if let Ok(mut slot) = s.try_borrow_mut() {
                if let Some(log) = slot.as_mut() {
                    log.push(value);
                }
            }
        });
    }

    /// Begin recording, or `None` if this thread already is.
    ///
    /// Nested recording is refused rather than shared: an inner recorder that
    /// silently joined an outer one would hand the outer caller records from a
    /// compilation it never asked about, and hand the inner caller a log it
    /// does not own.
    pub fn begin(&'static self) -> Option<Guard<T>> {
        self.slot.with(|s| {
            let mut slot = s.try_borrow_mut().ok()?;
            if slot.is_some() {
                return None;
            }
            *slot = Some(Vec::new());
            Some(Guard { journal: self })
        })
    }

    /// Stop recording and take what was recorded. Idempotent.
    fn end(&self) -> Vec<T> {
        self.slot.with(|s| {
            s.try_borrow_mut()
                .ok()
                .and_then(|mut slot| slot.take())
                .unwrap_or_default()
        })
    }
}

/// Recording is live for as long as this is.
///
/// Taking and dropping reach the same end state — the slot is cleared either
/// way — so an abandoned guard cannot leave the next compilation on this
/// thread appending to a log nobody owns.
#[must_use = "recording stops as soon as the guard is dropped"]
pub struct Guard<T: 'static> {
    journal: &'static Journal<T>,
}

impl<T: 'static> Guard<T> {
    /// Stop recording and take everything recorded.
    pub fn take(self) -> Vec<T> {
        self.journal.end()
    }
}

impl<T: 'static> Drop for Guard<T> {
    fn drop(&mut self) {
        let _ = self.journal.end();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use crate::journal::{Journal, JournalSlot};

    thread_local! {
        static SLOT: RefCell<Option<Vec<u32>>> = const { RefCell::new(None) };
    }
    static LOG: Journal<u32> = Journal::new(&SLOT as &JournalSlot<u32>);

    #[test]
    fn test_record_outside_a_guard_does_not_run_the_closure() {
        let mut built = false;
        LOG.record(|| {
            built = true;
            1
        });
        assert!(!built, "the closure must not run when nothing is recording");
        assert!(!LOG.recording());
    }

    #[test]
    fn test_record_collects_while_a_guard_is_live() {
        let g = LOG.begin().expect("a fresh thread is not recording");
        LOG.record(|| 1);
        LOG.push(2);
        assert_eq!(g.take(), vec![1, 2]);
    }

    #[test]
    fn test_record_closure_may_query_the_journal_it_is_writing_to() {
        let g = LOG.begin().expect("recorder starts");
        LOG.record(|| {
            assert!(LOG.recording(), "the closure runs while recording is on");
            7
        });
        assert_eq!(g.take(), vec![7]);
    }

    #[test]
    fn test_nested_guard_is_refused() {
        let outer = LOG.begin().expect("first guard starts");
        assert!(LOG.begin().is_none(), "a nested guard must refuse");
        LOG.record(|| 3);
        assert_eq!(outer.take(), vec![3]);
    }

    #[test]
    fn test_dropped_guard_stops_recording() {
        {
            let _g = LOG.begin().expect("guard starts");
            LOG.record(|| 4);
        }
        assert!(!LOG.recording());
        let g = LOG.begin().expect("a new guard starts clean");
        assert!(g.take().is_empty());
    }
}
