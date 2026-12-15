//! What the tail-call walk concludes about one returned call.
//!
//! Entry: a call that is the payload of a `return`. Exit: a [`TailVerdict`]. The
//! stamp and the journal line both read it, so they are one derivation and cannot
//! disagree about a site.

use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId};

use axle_hir::expr::HirCallExpr;

/// The conclusion about one returned call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TailVerdict {
    /// Every argument is a by-value scalar: the call may carry `tail`.
    Tail,
    /// Every argument is a by-value scalar or the storage this function's own
    /// read-only parameter was handed, which lives in its caller's frame: the
    /// call may carry `tail`.
    TailForwarding,
    /// An argument may point into the caller's frame, which a `tail` call
    /// releases before the callee reads it.
    Refused {
        /// Position of the first such argument, from zero.
        argument: usize,
    },
}

impl TailVerdict {
    /// The verdict for `call`, the payload of a `return`, in a function whose
    /// read-only parameters `is_read_only_param` says.
    pub(super) fn of(call: &HirCallExpr, is_read_only_param: impl Fn(ParamId) -> bool) -> Self {
        let mut forwarding = false;
        for (index, argument) in call.args.iter().enumerate() {
            let source = call.effect.read_only_arg_source(index);
            if argument.is_forwarded_as(source, &is_read_only_param) {
                forwarding = true;
            } else if !argument.ty.is_by_value_scalar() {
                return TailVerdict::Refused { argument: index };
            }
        }
        match forwarding {
            true => TailVerdict::TailForwarding,
            false => TailVerdict::Tail,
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
