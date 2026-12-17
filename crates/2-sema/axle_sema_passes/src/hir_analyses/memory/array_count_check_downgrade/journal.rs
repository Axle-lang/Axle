//! The decision journal's record of what `range` proved of a counted
//! allocation's element count.
//!
//! Entry: the proof stamped on one allocation, with the gap that kept each of
//! its two guards. Exit: two journal lines under the allocation's node, one per
//! guard — the sign guard and the size ceiling are separate questions, and each
//! is answered on its own evidence. A count nothing could bound files the same
//! premise under both, because both lines are the answer to a different
//! reader's question.

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::{ArrayCountCheck, ArrayCountProof, CountCeiling};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::PASS_NAME;

/// Why `range`'s interval for a count does not discharge a guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CountGap {
    /// `range` recorded no interval for the count node.
    NoInterval,
    /// The recorded interval is empty: the node is unreachable, which says
    /// nothing about a value.
    Unreachable,
    /// The recorded interval reaches below zero.
    MayBeNegative,
    /// The recorded interval has no upper end that fits an unsigned size.
    NotBoundedAbove,
}

impl CountGap {
    fn blocker(self) -> (Blocker, &'static str) {
        match self {
            CountGap::NoInterval => (
                Blocker::CountRangeNotProven,
                "`range` recorded no interval for the count",
            ),
            CountGap::Unreachable => (
                Blocker::CountRangeNotProven,
                "`range` recorded the empty interval for the count, which says nothing about a value",
            ),
            CountGap::MayBeNegative => (
                Blocker::CountMayBeNegative,
                "`range`'s interval for the count reaches below zero",
            ),
            CountGap::NotBoundedAbove => (
                Blocker::CountNotBoundedAbove,
                "`range`'s interval for the count has no upper end that fits an unsigned size",
            ),
        }
    }
}

/// The two guards of one allocation, as concluded.
pub(super) struct CountVerdicts {
    /// The sign guard: `Ok` when the count is proven non-negative.
    pub(super) sign: Result<(), CountGap>,
    /// The size ceiling: the proven upper end, or the gap.
    pub(super) ceiling: Result<u64, CountGap>,
}

impl CountVerdicts {
    /// The ceiling as the stamp carries it.
    pub(super) fn stamped_ceiling(&self) -> CountCeiling {
        match self.ceiling {
            Ok(at_most) => CountCeiling::AtMost(at_most),
            Err(_) => CountCeiling::Unproven,
        }
    }

    /// The proof for the allocation, given what it records now.
    pub(super) fn proof_over(&self, current: ArrayCountProof) -> ArrayCountProof {
        let check = match self.sign {
            Ok(()) => ArrayCountCheck::None,
            Err(_) => current.check,
        };
        ArrayCountProof {
            check,
            ceiling: self.stamped_ceiling(),
        }
    }

    /// File both guards' verdicts under the allocation `node`.
    pub(super) fn file(&self, node: HirNodeId) {
        let sign = self.sign;
        record(move || match sign {
            Ok(()) => guard_line(
                node,
                Outcome::Applied(Reason::ProvenNonNegativeCount),
                "the sign guard is dropped: `range` proved the count non-negative",
            ),
            Err(gap) => {
                let (blocker, words) = gap.blocker();
                guard_line(
                    node,
                    Outcome::Declined(blocker),
                    format!("the sign guard stays: {words}"),
                )
            }
        });

        let ceiling = self.ceiling;
        record(move || match ceiling {
            Ok(at_most) => guard_line(
                node,
                Outcome::Applied(Reason::CountBoundedAbove),
                format!(
                    "the size-overflow trap is decided against a ceiling of {at_most} elements"
                ),
            ),
            Err(gap) => {
                let (blocker, words) = gap.blocker();
                guard_line(
                    node,
                    Outcome::Declined(blocker),
                    format!("the size-overflow trap stays: {words}"),
                )
            }
        });
    }
}

/// One journal line about a guard of the allocation `node`.
fn guard_line(node: HirNodeId, outcome: Outcome, detail: impl Into<String>) -> Decision {
    Decision {
        pass: PASS_NAME,
        function: None,
        node: Some(node),
        subject: Subject::ArrayCountGuard,
        outcome,
        detail: detail.into(),
    }
}
