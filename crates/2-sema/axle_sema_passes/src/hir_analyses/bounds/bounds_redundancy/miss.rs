//! Why a dominating access did not cover another, and the journal entries that
//! carry the verdict.

use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

/// Why a dominating access did not cover this one — the premise a reader can
/// supply, in place of the one word the stamp's default left.
#[derive(Clone, Copy)]
pub(super) enum CoverMiss {
    DominatingGuardOnAnotherArray,
    DominatingIndexVariableDiffers,
    DominatingGuardWasElided,
    IndexOffsetNegative,
    DominatingOffsetTooNarrow,
    IndexNotProvenNonNegative,
    NoDominator,
}

impl CoverMiss {
    /// The blocker a reader queries this refusal under.
    fn blocker(self) -> Blocker {
        match self {
            CoverMiss::DominatingGuardOnAnotherArray => Blocker::DominatingGuardOnAnotherArray,
            CoverMiss::DominatingIndexVariableDiffers => Blocker::DominatingIndexVariableDiffers,
            CoverMiss::DominatingGuardWasElided => Blocker::DominatingGuardWasElided,
            CoverMiss::IndexOffsetNegative => Blocker::IndexOffsetNegative,
            CoverMiss::DominatingOffsetTooNarrow => Blocker::DominatingOffsetTooNarrow,
            CoverMiss::IndexNotProvenNonNegative => Blocker::IndexNotProvenNonNegative,
            CoverMiss::NoDominator => Blocker::NoUpperRelation,
        }
    }

    /// The obligation as it was posed, for the verdict's `detail`.
    fn detail(self) -> &'static str {
        match self {
            CoverMiss::DominatingGuardOnAnotherArray => {
                "a dominating guard exists but on a different array"
            }
            CoverMiss::DominatingIndexVariableDiffers => {
                "a dominating guard on this array indexes a different variable"
            }
            CoverMiss::DominatingGuardWasElided => {
                "the dominating access on this array and variable carries no guard of its own"
            }
            CoverMiss::IndexOffsetNegative => {
                "the access's index offset is negative, so its lower bound is not established"
            }
            CoverMiss::DominatingOffsetTooNarrow => {
                "the dominating guard on this array and variable covers a smaller offset"
            }
            CoverMiss::IndexNotProvenNonNegative => {
                "the shared index variable is not proven non-negative"
            }
            CoverMiss::NoDominator => {
                "no dominating access on this array guards the same index variable"
            }
        }
    }

    /// How close the miss came: a condition tested later in `cover_gap` is the
    /// more specific premise, and the closest one is what a reader can act on.
    fn rank(self) -> u8 {
        match self {
            CoverMiss::NoDominator => 0,
            CoverMiss::DominatingGuardOnAnotherArray => 1,
            CoverMiss::DominatingIndexVariableDiffers => 2,
            CoverMiss::DominatingGuardWasElided => 3,
            CoverMiss::IndexOffsetNegative => 4,
            CoverMiss::DominatingOffsetTooNarrow => 5,
            CoverMiss::IndexNotProvenNonNegative => 6,
        }
    }

    pub(super) fn closest(self, other: Self) -> Self {
        if other.rank() > self.rank() {
            other
        } else {
            self
        }
    }
}

/// What the walk concluded for one access.
pub(super) enum AccessCover {
    Elided,
    /// Kept checked; `miss` is the premise that stopped the closest dominator.
    Kept {
        miss: Option<CoverMiss>,
    },
}

/// File one access's verdict — the rule that covered it, or the premise that
/// stopped a covering dominator.
pub(super) fn file_access(node: HirNodeId, cover: AccessCover) {
    let (outcome, detail) = match cover {
        AccessCover::Elided => (
            Outcome::Applied(Reason::DominatingGuard),
            "a dominating guard on the same array and index variable covers this access",
        ),
        AccessCover::Kept { miss } => {
            let miss = miss.unwrap_or(CoverMiss::NoDominator);
            (Outcome::Declined(miss.blocker()), miss.detail())
        }
    };
    record(move || Decision {
        pass: "bounds_redundancy",
        function: None,
        node: Some(node),
        subject: Subject::BoundsCheck,
        outcome,
        detail: detail.to_string(),
    });
}

/// File the refusal of a whole body the structured walk could not model,
/// anchored on the function rather than a node — no access here reached a
/// verdict, so naming the function is the reach a reader has.
pub(super) fn file_whole_body(function: FunctionId) {
    record(move || Decision {
        pass: "bounds_redundancy",
        function: Some(function),
        node: None,
        subject: Subject::BoundsCheck,
        outcome: Outcome::Declined(Blocker::ControlFlowNotModelled),
        detail: "the body holds a construct the structured dominance walk does not model"
            .to_string(),
    });
}
