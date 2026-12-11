//! The thread-local log a compilation run writes its decisions to.
//!
//! Entry: a pass calls `record` with a closure. Exit: the decision is in the
//! live recorder's log, or the closure never ran because nobody listens.

use std::cell::RefCell;

use axle_common::journal::{Guard, Journal, JournalSlot};

use crate::Decision;

thread_local! {
    /// `Some` while a [`Recorder`] is live on this thread.
    static SLOT: RefCell<Option<Vec<Decision>>> = const { RefCell::new(None) };
}

/// The journal itself. The mechanism — the borrow discipline, the nesting
/// refusal, the destructor — is [`axle_common::journal`]; what belongs here is
/// the vocabulary a pass writes in.
static JOURNAL: Journal<Decision> = Journal::new(&SLOT as &JournalSlot<Decision>);

/// Record a decision, if this thread is recording.
///
/// The closure is the point: a pass calls this on both its paths, and a run
/// with no recorder pays one thread-local read. Nothing is formatted, and the
/// `detail` string is never built.
pub fn record(f: impl FnOnce() -> Decision) {
    JOURNAL.record(f);
}

/// Whether this thread is recording — for a caller that wants to skip work
/// larger than one closure.
pub fn recording() -> bool {
    JOURNAL.recording()
}

/// Starts recording on this thread and collects what the compilation decided.
///
/// Nested recorders are not supported and not needed: the outer one keeps its
/// log and [`Recorder::new`] returns `None`, so a caller cannot silently lose
/// records to a recorder it did not know about.
pub type Recorder = Guard<Decision>;

/// Begin recording, or `None` if this thread is already recording.
pub fn recorder() -> Option<Recorder> {
    JOURNAL.begin()
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::stamp::Reason;

    use super::*;
    use crate::{Blocker, Outcome, Subject};

    fn decision(subject: Subject, outcome: Outcome) -> Decision {
        Decision {
            pass: "test",
            function: None,
            node: Some(HirNodeId(7)),
            subject,
            outcome,
            detail: String::new(),
        }
    }

    /// Nothing is recorded, and nothing is even built, outside a recorder.
    #[test]
    fn test_record_outside_a_recorder_does_not_run_the_closure() {
        let mut built = false;
        record(|| {
            built = true;
            decision(
                Subject::BoundsCheck,
                Outcome::Applied(Reason::DominatingGuard),
            )
        });
        assert!(!built, "the closure must not run when nothing is recording");
        assert!(!recording());
    }

    /// Both outcomes reach the log — the refusal is the half that did not exist
    /// before this module.
    #[test]
    fn test_recorder_collects_both_outcomes() {
        let r = recorder().expect("a fresh thread is not recording");
        record(|| {
            decision(
                Subject::BoundsCheck,
                Outcome::Applied(Reason::DominatingGuard),
            )
        });
        record(|| {
            decision(
                Subject::DivGuard,
                Outcome::Declined(Blocker::DivisorNotLiteral),
            )
        });
        let log = r.take();
        assert_eq!(log.len(), 2);
        assert!(log[0].outcome.applied());
        assert_eq!(
            log[1].outcome,
            Outcome::Declined(Blocker::DivisorNotLiteral)
        );
    }

    /// Building a decision is caller code, and caller code may ask whether
    /// anyone is listening. Running the closure under the journal's own mutable
    /// borrow would turn that question into a panic on a debugging path.
    #[test]
    fn test_record_closure_may_query_the_journal_it_is_writing_to() {
        let r = recorder().expect("recorder starts");
        record(|| {
            assert!(recording(), "the closure runs while recording is on");
            decision(
                Subject::BoundsCheck,
                Outcome::Applied(Reason::DominatingGuard),
            )
        });
        assert_eq!(r.take().len(), 1);
    }

    /// A second recorder refuses rather than stealing the first one's log.
    #[test]
    fn test_nested_recorder_is_refused() {
        let outer = recorder().expect("first recorder starts");
        assert!(recorder().is_none(), "a nested recorder must refuse");
        record(|| {
            decision(
                Subject::Assume,
                Outcome::Declined(Blocker::ProvenButNothingWouldUseIt),
            )
        });
        assert_eq!(outer.take().len(), 1);
    }

    /// Dropping a recorder without taking it stops recording, so the next run
    /// on this thread starts clean.
    #[test]
    fn test_dropped_recorder_stops_recording() {
        {
            let _r = recorder().expect("recorder starts");
            record(|| {
                decision(
                    Subject::BoundsCheck,
                    Outcome::Applied(Reason::DominatingGuard),
                )
            });
        }
        assert!(!recording());
        let r = recorder().expect("a new recorder starts clean");
        assert!(r.take().is_empty());
    }
}
