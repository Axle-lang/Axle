//! The decision-journal record of each read-only argument
//! `read_only_forwarding` forwards without a copy: the pass files one line per
//! forwarded argument, from the site the walk reached.
//!
//! Entry: the caller and the call node of a forwarded argument. Exit: one line
//! saying the callee reads the storage this function was handed. An argument
//! that is not the caller's own read-only parameter files nothing.

use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Decision, Outcome, Subject};

/// The schedule label a journal line is filed under.
pub(super) const PASS: &str = "read_only_forwarding";

/// Where a forwarded argument was reached: the caller, its name and the call.
#[derive(Debug, Clone, Copy)]
pub(super) struct ForwardSite<'a> {
    /// The function that hands its read-only parameter on.
    pub(super) function: FunctionId,
    /// Its name, for the line's detail.
    pub(super) function_name: &'a str,
    /// The call whose argument is forwarded.
    pub(super) node: HirNodeId,
}

impl ForwardSite<'_> {
    /// File the line for one forwarded argument.
    pub(super) fn file(self) {
        record(move || Decision {
            pass: PASS,
            function: Some(self.function),
            node: Some(self.node),
            subject: Subject::ParameterAbi,
            outcome: Outcome::Applied(Reason::ArgumentForwardedWithoutCopy),
            detail: format!(
                "`{}` hands its read-only parameter on to a callee that only reads it, so the \
                 callee reads the storage this function was handed",
                self.function_name
            ),
        });
    }
}
