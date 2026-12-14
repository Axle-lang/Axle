//! What the tail-call walk concludes about one returned call.
//!
//! Entry: a call that is the payload of a `return`. Exit: a [`TailVerdict`]. The
//! stamp and the journal line both read it, so they are one derivation and cannot
//! disagree about a site.

use axle_hir_core::ids::{FunctionId, HirNodeId};

use axle_hir::expr::HirCallExpr;

/// The conclusion about one returned call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TailVerdict {
    /// Every argument is a by-value scalar: the call may carry `tail`.
    Tail,
    /// An argument may point into the caller's frame, which a `tail` call
    /// releases before the callee reads it.
    Refused {
        /// Position of the first such argument, from zero.
        argument: usize,
    },
}

impl TailVerdict {
    /// The verdict for `call`, the payload of a `return`.
    pub(super) fn of(call: &HirCallExpr) -> Self {
        let first_not_scalar = call
            .args
            .iter()
            .position(|argument| !argument.ty.is_by_value_scalar());
        match first_not_scalar {
            Some(argument) => TailVerdict::Refused { argument },
            None => TailVerdict::Tail,
        }
    }
}

/// Where a verdict was reached: the schedule row, the function and the call.
#[derive(Debug, Clone, Copy)]
pub(super) struct TailSite {
    /// The schedule row that ran the walk.
    pub(super) pass: &'static str,
    /// The function whose body holds the `return`.
    pub(super) function: FunctionId,
    /// The returned call.
    pub(super) call: HirNodeId,
}
