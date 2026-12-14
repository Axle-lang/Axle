//! The decision-journal record of each calling convention `call_convention`
//! settles.
//!
//! Entry: a function that holds a body and its [`ConventionVerdict`]. Exit: one
//! line saying that every caller is a direct call, or naming the edge that keeps
//! the C convention. A native or unreached function holds no body, is never
//! compiled here, and files nothing.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::verdict::{ConventionVerdict, Keeper};

const PASS: &str = "call_convention";

impl ConventionVerdict {
    /// File this verdict for `function`, named `function_name`.
    pub(super) fn file(self, function: FunctionId, function_name: &str) {
        record(|| {
            let (outcome, words) = match self {
                ConventionVerdict::Fast => (
                    Outcome::Applied(Reason::EveryCallerIsADirectCall),
                    "every caller is a direct call this program emits, so the private convention is agreed by both ends",
                ),
                ConventionVerdict::KeepsC(keeper) => {
                    (Outcome::Declined(keeper.blocker()), keeper.words())
                }
            };
            Decision {
                pass: PASS,
                function: Some(function),
                node: None,
                subject: Subject::CallingConvention,
                outcome,
                detail: format!("`{function_name}`: {words}"),
            }
        });
    }
}

impl Keeper {
    fn blocker(self) -> Blocker {
        match self {
            Keeper::AddressTaken => Blocker::FunctionAddressTaken,
            Keeper::ForeignCaller => Blocker::CalledFromOutsideTheProgram,
            Keeper::NotAFreeFunction => Blocker::CalledThroughOtherLowerers,
        }
    }

    fn words(self) -> &'static str {
        match self {
            Keeper::AddressTaken => {
                "its address is taken (a dispatch row, a spawn target or a function value), so a call this program does not emit may reach it"
            }
            Keeper::ForeignCaller => {
                "a caller outside the program reaches it: a native symbol, an `extern \"C\"` export or the program entry"
            }
            Keeper::NotAFreeFunction => {
                "a constructor, destructor or method is also called through paths outside the call lowerer"
            }
        }
    }
}
