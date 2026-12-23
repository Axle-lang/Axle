//! What the pass tells the decision journal about the releases a type alone
//! does not settle, applied and refused alike.
//!
//! Entry: a verdict and the function or the initialiser it is about. Exit: one
//! [`Subject::NameRelease`] line.

use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

/// What a [`Subject::NameRelease`] line is about.
#[derive(Clone, Copy)]
pub(in super::super) enum ReleaseSite {
    /// The value a name is declared with.
    Initialiser(HirNodeId),
    /// A name of the function, or what it returns, whatever the node.
    Function(FunctionId),
}

/// File `outcome` for the release at `site`.
pub(in super::super) fn note_name_release(
    site: ReleaseSite,
    outcome: Outcome,
    detail: impl Into<String>,
) {
    let (function, node) = match site {
        ReleaseSite::Initialiser(node) => (None, Some(node)),
        ReleaseSite::Function(function) => (Some(function), None),
    };
    let detail = detail.into();
    record(move || Decision {
        pass: "drop_insertion",
        function,
        node,
        subject: Subject::NameRelease,
        outcome,
        detail,
    });
}

/// File whether whoever holds the function value at `site` frees its
/// environment.
pub(in super::super) fn note_environment_release(site: ReleaseSite, holder_frees: bool) {
    let (outcome, detail) = match holder_frees {
        true => (
            Outcome::Applied(Reason::NobodyElseHoldsTheEnvironment),
            "the environment has one holder, which frees it",
        ),
        false => (
            Outcome::Declined(Blocker::EnvironmentHeldElsewhere),
            "somebody else may hold the environment",
        ),
    };
    note_name_release(site, outcome, detail);
}
