//! Which refusals point at something a reader can make true.
//!
//! Entry: a [`Blocker`]. Exit: a yes or no derived from the blocker's own
//! repair line, so the classification and the text a reader is shown cannot
//! disagree and no second list of dead ends exists to drift.

use super::Blocker;

/// How a repair line opens when the refusal has nothing to supply: a choice the
/// pass made, a site that was never examined, or a design limit.
const NO_ACTION_OPENING: &str = "nothing";

impl Blocker {
    /// Whether a reader can act on this refusal: it names a premise to supply,
    /// rather than a choice, a dead end or a gap in what the pass examined.
    ///
    /// Conservative toward the reader: an answer is a premise unless the repair
    /// line says outright that there is nothing to do, so a new variant is
    /// listed as actionable until its text says otherwise.
    pub fn points_at_a_premise(self) -> bool {
        !self.what_would_unblock().starts_with(NO_ACTION_OPENING)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Refusals whose repair line opens with `nothing`: a premise would be
    /// invented for them.
    const DEAD_ENDS: [Blocker; 14] = [
        Blocker::ObligationNeverPosed,
        Blocker::CastOutsideBoundedIndexSlot,
        Blocker::BodyNotAnalysable,
        Blocker::SplitOutOfItsCaller,
        Blocker::HandleClassHasNoStorage,
        Blocker::NothingToDo,
        Blocker::ProvenButNothingWouldUseIt,
        Blocker::SiblingPointerParameter,
        Blocker::AccessAlreadyWalksInStep,
        Blocker::TripCountBelowVectorFloor,
        Blocker::LocalIdSpaceExhausted,
        Blocker::NativeNotWhitelisted,
        Blocker::BothArmsLeaveColdly,
        Blocker::LoadReadsTheRawSlot,
    ];

    /// Refusals that name a premise a reader can supply.
    const ACTIONABLE: [Blocker; 8] = [
        Blocker::NoUpperRelation,
        Blocker::IndexNotProvenNonNegative,
        Blocker::DivisorNotProvenPositive,
        Blocker::DivisorNotLoopInvariant,
        Blocker::TripCountUnknown,
        Blocker::LoopContainsCall,
        Blocker::BindingNullabilityNotProven,
        Blocker::PassGatedOut,
    ];

    #[test]
    fn test_points_at_a_premise_dead_ends_do_not() {
        for blocker in DEAD_ENDS {
            assert!(!blocker.points_at_a_premise(), "{blocker:?}");
        }
    }

    #[test]
    fn test_points_at_a_premise_a_supplied_premise_does() {
        for blocker in ACTIONABLE {
            assert!(blocker.points_at_a_premise(), "{blocker:?}");
        }
    }
}
