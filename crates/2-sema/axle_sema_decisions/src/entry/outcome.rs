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
    /// A whole pass ran and the program came out different. Observed from
    /// outside by a fingerprint, so no rule was proved and no [`Reason`] can be
    /// named; `Applied(Reason::Conservative)` would claim "nothing was proven"
    /// about a pass that rewrote something.
    PassChangedProgram,
    /// The pass looked and refused, for want of this premise.
    Declined(Blocker),
}

impl Outcome {
    /// Whether the pass concluded: a rule was applied, or a whole pass changed
    /// the program.
    pub fn applied(self) -> bool {
        match self {
            Outcome::Applied(_) | Outcome::PassChangedProgram => true,
            Outcome::Declined(_) => false,
        }
    }

    /// Whether this is a refusal that points at something to make true, as
    /// opposed to a choice, a dead end or an access the domain never saw.
    pub fn names_missing_premise(self) -> bool {
        match self {
            Outcome::Declined(blocker) => blocker.points_at_a_premise(),
            Outcome::Applied(_) | Outcome::PassChangedProgram => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_applied_a_pass_that_changed_the_program_counts_as_concluded() {
        assert!(Outcome::PassChangedProgram.applied());
        assert!(Outcome::Applied(Reason::DominatingGuard).applied());
        assert!(!Outcome::Declined(Blocker::NothingToDo).applied());
    }

    #[test]
    fn test_names_missing_premise_a_pass_effect_is_not_a_refusal() {
        assert!(!Outcome::PassChangedProgram.names_missing_premise());
    }

    #[test]
    fn test_names_missing_premise_a_supplied_premise_is_named() {
        assert!(Outcome::Declined(Blocker::NoUpperRelation).names_missing_premise());
    }

    #[test]
    fn test_names_missing_premise_a_dead_end_is_not_named() {
        assert!(!Outcome::Declined(Blocker::ProvenButNothingWouldUseIt).names_missing_premise());
        assert!(!Outcome::Declined(Blocker::ObligationNeverPosed).names_missing_premise());
    }

    #[test]
    fn test_names_missing_premise_an_applied_rule_is_not_a_refusal() {
        assert!(!Outcome::Applied(Reason::DominatingGuard).names_missing_premise());
    }
}
