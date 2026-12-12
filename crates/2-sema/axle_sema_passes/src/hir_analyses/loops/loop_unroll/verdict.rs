//! A loop's unroll verdict and the journal line that records it.
//!
//! The directive says what the back end is told; the [`Cause`] says which rule
//! said it. They are decided together — the deciding ladders return both — so the
//! journal never has to infer a rule from the directive, which cannot tell a
//! short trip count from a strided scatter (both end in `NoVectorize`) nor a
//! gather body from the vector main loop (both end in `Boost`).

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::LoopUnrollDirective;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

/// The rule that fixed a loop's directive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cause {
    /// A source annotation decides; no heuristic is consulted.
    SourceAnnotation,
    /// A short constant range wraps an inner loop not proven small.
    SmallRangeOverHeavyInnerLoop,
    /// The proven trip count is under the floor a vector rewrite needs.
    TripCountBelowVectorFloor,
    /// The loop is the main loop `auto_vectorize` emitted.
    VectorMainLoop,
    /// A non-affine indexed read in a small, call-free body.
    GatherBody,
    /// The body scatters with a stride the vectoriser cannot widen.
    StridedScatter,
    /// No rule applies; the back end keeps its own default.
    NoRuleApplies,
}

impl Cause {
    /// The journal outcome and the one-line detail for this rule.
    ///
    /// A refusal names the missing premise: the three refusals are three
    /// different next steps, so none shares a [`Blocker`] with another.
    fn outcome(self) -> (Outcome, &'static str) {
        match self {
            Cause::SourceAnnotation => (
                Outcome::Applied(Reason::SourceAnnotationDecides),
                "an `@unroll` / `@vectorize` annotation decides it",
            ),
            Cause::VectorMainLoop => (
                Outcome::Applied(Reason::VectorMainLoopLatencyBound),
                "the vector main loop is one op per iteration, so interleaving hides its latency",
            ),
            Cause::GatherBody => (
                Outcome::Applied(Reason::GatherBodyLatencyBound),
                "a cheap call-free body with a non-affine read overlaps its cache misses",
            ),
            Cause::SmallRangeOverHeavyInnerLoop => (
                Outcome::Declined(Blocker::InnerLoopNotProvenSmall),
                "a short outer range around an inner loop not proven small is not unrolled",
            ),
            Cause::TripCountBelowVectorFloor => (
                Outcome::Declined(Blocker::TripCountBelowVectorFloor),
                "the proven trip count is under the floor a vector rewrite pays off at",
            ),
            Cause::StridedScatter => (
                Outcome::Declined(Blocker::StridedScatterAccess),
                "the body's strided scatter is not widened",
            ),
            Cause::NoRuleApplies => (
                Outcome::Declined(Blocker::NothingToDo),
                "nothing raises or lowers the backend's own default",
            ),
        }
    }
}

/// A directive together with the rule that chose it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Verdict {
    /// What the back end is told.
    pub(super) directive: LoopUnrollDirective,
    /// Which rule said so.
    pub(super) cause: Cause,
}

impl Verdict {
    /// Pair a directive with its rule.
    pub(super) fn new(directive: LoopUnrollDirective, cause: Cause) -> Self {
        Self { directive, cause }
    }

    /// File the verdict in the decision journal and return the directive to stamp.
    ///
    /// One hook where the verdict lands rather than one at each `return` of the
    /// deciding ladders: the verdict is a value, so recording it there covers
    /// every path by construction and keeps the ladders pure.
    pub(super) fn file(self, node: Option<HirNodeId>) -> LoopUnrollDirective {
        let (outcome, detail) = self.cause.outcome();
        record(move || Decision {
            pass: "loop_unroll",
            function: None,
            node,
            subject: Subject::TripCount,
            outcome,
            detail: detail.to_string(),
        });
        self.directive
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use axle_sema_decisions::recorder;

    use super::*;

    const ALL_CAUSES: [Cause; 7] = [
        Cause::SourceAnnotation,
        Cause::SmallRangeOverHeavyInnerLoop,
        Cause::TripCountBelowVectorFloor,
        Cause::VectorMainLoop,
        Cause::GatherBody,
        Cause::StridedScatter,
        Cause::NoRuleApplies,
    ];

    #[test]
    fn test_outcome_each_cause_files_its_own_rule() {
        let expected = [
            Outcome::Applied(Reason::SourceAnnotationDecides),
            Outcome::Declined(Blocker::InnerLoopNotProvenSmall),
            Outcome::Declined(Blocker::TripCountBelowVectorFloor),
            Outcome::Applied(Reason::VectorMainLoopLatencyBound),
            Outcome::Applied(Reason::GatherBodyLatencyBound),
            Outcome::Declined(Blocker::StridedScatterAccess),
            Outcome::Declined(Blocker::NothingToDo),
        ];
        for (cause, want) in ALL_CAUSES.into_iter().zip(expected) {
            assert_eq!(cause.outcome().0, want, "{cause:?}");
        }
    }

    #[test]
    fn test_outcome_no_two_causes_share_a_reason() {
        let mut seen: Vec<Outcome> = Vec::new();
        for cause in ALL_CAUSES {
            let outcome = cause.outcome().0;
            assert!(!seen.contains(&outcome), "{cause:?} repeats {outcome:?}");
            seen.push(outcome);
        }
    }

    fn filed(verdict: Verdict) -> (LoopUnrollDirective, Decision) {
        let recording = recorder().expect("a fresh thread is not recording");
        let directive = verdict.file(Some(HirNodeId::new(9)));
        let mut log = recording.take();
        assert_eq!(log.len(), 1);
        (directive, log.remove(0))
    }

    #[test]
    fn test_file_disable_records_the_inner_loop_not_a_call() {
        let (directive, line) = filed(Verdict::new(
            LoopUnrollDirective::Disable,
            Cause::SmallRangeOverHeavyInnerLoop,
        ));
        assert_eq!(directive, LoopUnrollDirective::Disable);
        assert_eq!(
            line.outcome,
            Outcome::Declined(Blocker::InnerLoopNotProvenSmall)
        );
        assert_eq!(line.node, Some(HirNodeId::new(9)));
    }

    #[test]
    fn test_file_boost_records_the_rule_that_earned_it() {
        let factor = NonZeroU32::new(4).expect("literal is non-zero");
        let (_, line) = filed(Verdict::new(
            LoopUnrollDirective::Boost(factor),
            Cause::GatherBody,
        ));
        assert_eq!(
            line.outcome,
            Outcome::Applied(Reason::GatherBodyLatencyBound)
        );
    }

    #[test]
    fn test_file_inherit_records_that_nothing_applied() {
        let (_, line) = filed(Verdict::new(
            LoopUnrollDirective::Inherit,
            Cause::NoRuleApplies,
        ));
        assert_eq!(line.outcome, Outcome::Declined(Blocker::NothingToDo));
    }
}
