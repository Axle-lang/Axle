//! The verdict of a decision: applied under a rule, or declined for want of a
//! premise. The two halves are distinct enumerations, so a refusal can never
//! read as a proof.

use axle_hir_core::stamp::Reason;

use crate::Blocker;

/// Applied under a rule, or refused for want of a premise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The pass concluded, under this rule — the same vocabulary the resulting
    /// `Stamped` field carries.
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
