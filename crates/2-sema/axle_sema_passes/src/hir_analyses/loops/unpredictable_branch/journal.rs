//! The decision journal's record of each select-shaped `if` the walk weighs.
//!
//! Entry: a [`BranchVerdict`] and the `if` it was reached for. Exit: one line per
//! `if` whose arms only assign cheap scalars: the rule that tagged it, or the
//! first premise it lacked. An `if` whose arms are anything else is not a
//! candidate and files nothing: reporting every ordinary branch of the program
//! would bury the few a reader asked about.

use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::verdict::{BranchSite, BranchVerdict};

const PASS: &str = "unpredictable_branch";

impl BranchVerdict {
    /// File this verdict for the `if` at `site`.
    pub(super) fn file(self, site: BranchSite) {
        record(move || {
            let (outcome, detail) = match self {
                BranchVerdict::Unpredictable => (
                    Outcome::Applied(Reason::ChoiceFollowsLoadedData),
                    "the arms assign only cheap scalars and the condition orders two loaded values, so the data decides the choice and it stays a conditional move"
                        .to_string(),
                ),
                BranchVerdict::OutsideAnyLoop => (
                    Outcome::Declined(Blocker::BranchOutsideAnyLoop),
                    "the choice follows loaded data, but the `if` sits outside every loop, so it runs once per call"
                        .to_string(),
                ),
                BranchVerdict::ConditionNotTwoLoadedValues => (
                    Outcome::Declined(Blocker::ConditionNotTwoLoadedValues),
                    "the arms are a select, but the condition is not an ordering comparison of two values read from memory"
                        .to_string(),
                ),
                BranchVerdict::ConditionFedByItsOwnResult => (
                    Outcome::Declined(Blocker::ConditionFedByItsOwnResult),
                    "the condition reads a local the arms assign, a loop-carried chain whose branch is almost always one way"
                        .to_string(),
                ),
            };
            Decision {
                pass: PASS,
                function: site.function,
                node: Some(site.condition),
                subject: Subject::BranchHint,
                outcome,
                detail,
            }
        });
    }
}
