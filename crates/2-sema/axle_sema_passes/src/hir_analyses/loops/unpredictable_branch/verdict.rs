//! What the unpredictable-branch walk concludes about one `if`.
//!
//! Entry: an `if` and whether a loop encloses it. Exit: a [`BranchVerdict`] for
//! every `if` whose arms are a select-able diamond, and nothing for any other
//! `if`, which was never a candidate. The stamp is written from `Unpredictable`
//! alone and the journal line is filed from the same value, so the two cannot
//! disagree about a site.

use axle_hir_core::ids::{FunctionId, HirNodeId};

use axle_hir::stmt::{HirIfStmt, SelectVerdict};

/// Whether a loop encloses the `if` being weighed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LoopResidency {
    /// At least one loop of the enclosing function or lambda body encloses it.
    InLoop,
    /// No loop of the enclosing function or lambda body encloses it.
    OutsideLoops,
}

/// The conclusion about one select-shaped `if`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BranchVerdict {
    /// The data decides the choice and a loop repeats it: tag the branch.
    Unpredictable,
    /// The choice follows loaded data, but nothing repeats it.
    OutsideAnyLoop,
    /// The condition is not an ordering comparison of two memory reads.
    ConditionNotTwoLoadedValues,
    /// The condition reads a local the arms assign.
    ConditionFedByItsOwnResult,
}

impl BranchVerdict {
    /// The verdict for `branch`, or `None` when the `if` is not a select-able
    /// diamond.
    ///
    /// The shape premises come first and the loop last: the shape belongs to
    /// the `if`, and a loop is only worth reporting once nothing else refuses.
    pub(super) fn of(branch: &HirIfStmt, residency: LoopResidency) -> Option<Self> {
        match branch.select_verdict() {
            SelectVerdict::NotADiamond => None,
            SelectVerdict::ConditionNotTwoLoadedValues => {
                Some(BranchVerdict::ConditionNotTwoLoadedValues)
            }
            SelectVerdict::ConditionFedByItsOwnResult => {
                Some(BranchVerdict::ConditionFedByItsOwnResult)
            }
            SelectVerdict::DataDecides => match residency {
                LoopResidency::InLoop => Some(BranchVerdict::Unpredictable),
                LoopResidency::OutsideLoops => Some(BranchVerdict::OutsideAnyLoop),
            },
        }
    }
}

/// Where a verdict was reached: the function (none inside a lambda) and the
/// condition node the stamp is keyed by.
#[derive(Debug, Clone, Copy)]
pub(super) struct BranchSite {
    /// The function whose body holds the `if`.
    pub(super) function: Option<FunctionId>,
    /// The `if`'s condition.
    pub(super) condition: HirNodeId,
}
