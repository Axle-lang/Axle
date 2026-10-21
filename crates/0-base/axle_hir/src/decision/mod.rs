//! The decision journal — what each pass concluded, **and what it refused**.
//!
//! # Pipeline role
//!
//! [`Stamped`](crate::Stamped) records the facts that hold, with the pass and
//! rule behind each. That covers half the question a reader actually asks. The
//! other half — *why did this optimisation not apply here* — had no answer at
//! all: an unapplied optimisation leaves a default value behind, and a default
//! is indistinguishable from a pass that never looked.
//!
//! One facility in the whole compiler said otherwise: `AXLE_REL_TRACE` logs
//! both outcomes of every bounds obligation, positive and negative. It is also
//! the only pass anyone can debug without reading its source. This module is
//! that idea, generalised into a queryable record instead of a stderr stream.
//!
//! # Why a thread-local, and not a parameter
//!
//! The alternative is a sink threaded through every pass signature. Fifty
//! passes would carry a parameter that a handful use, and the schedule's own
//! `Schedule<HirProgram, S, C>` sink type would change for all of them. The
//! journal is a property of a *compilation run*, not of the program, so it is
//! also not a field on [`HirProgram`](crate::HirProgram) — which is `Clone`,
//! and cloning a log is meaningless.
//!
//! Thread-local rather than global because the point of the tooling built on
//! this is to compile several variants and compare them; two variants on two
//! threads must not interleave their records.
//!
//! # Cost when off
//!
//! [`record`] takes a closure. Nothing is built, formatted or allocated unless
//! a [`Recorder`] is live on this thread — the same discipline `rel_trace!`
//! already applies to its formatting.

mod blocker;
pub mod fields;
mod repair;
mod subject;

use std::cell::RefCell;

pub use blocker::Blocker;
pub use subject::Subject;

use axle_common::journal::{Guard, Journal, JournalSlot};

use crate::ids::{FunctionId, HirNodeId};
use crate::Reason;

/// What a pass concluded at one site.
#[derive(Debug, Clone)]
pub struct Decision {
    /// The pass, spelled as its schedule label so a journal line and a
    /// schedule row read as the same thing.
    pub pass: &'static str,
    /// The function the site belongs to, when the pass knows it.
    pub function: Option<FunctionId>,
    /// The HIR node the decision is about, when the pass knows it.
    ///
    /// Typed, and not the `u32` it is spelled as inside: the two fields sit
    /// side by side and every consumer that places a decision reads one against
    /// a set built from the other. A pass that files an index of its own — a
    /// CFG node, a sequence number — under this name is answering a different
    /// question in the same words, and the reader is told the wrong site with
    /// no sign anything went wrong.
    pub node: Option<HirNodeId>,
    /// What was being decided. The axis, not the verdict — and a closed
    /// enumeration, because a misspelled axis files a verdict no query
    /// returns and no reader misses.
    pub subject: Subject,
    /// The verdict.
    pub outcome: Outcome,
    /// The obligation as it was posed, or what was missing. Free text because
    /// it carries terms and numbers a type cannot enumerate; the *classifying*
    /// part is `outcome`.
    pub detail: String,
}

/// Applied under a rule, or refused for want of a premise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The pass concluded, under this rule — the same vocabulary the resulting
    /// [`Stamped`](crate::Stamped) field carries.
    Applied(Reason),
    /// The pass looked and refused, for want of this premise.
    Declined(Blocker),
}

impl Outcome {
    /// Whether the pass concluded.
    pub fn applied(self) -> bool {
        matches!(self, Outcome::Applied(_))
    }

    /// Whether this is a refusal that points at something to make true, as
    /// opposed to an access the domain never saw.
    pub fn names_missing_premise(self) -> bool {
        matches!(self, Outcome::Declined(blocker) if blocker != Blocker::ObligationNeverPosed)
    }
}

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
    use super::*;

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
