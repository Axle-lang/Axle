//! What the tail-call walk concludes about one returned call.
//!
//! Entry: a call that is the payload of a `return`. Exit: a [`TailVerdict`]. The
//! stamp and the journal line both read it, so they are one derivation and cannot
//! disagree about a site.

use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId};

use axle_hir::expr::{ArgumentReach, HirCallExpr};

/// The conclusion about one returned call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TailVerdict {
    /// Every argument is a by-value scalar: the call may carry `tail`.
    Tail,
    /// Every argument is a by-value scalar or the storage this function's own
    /// read-only parameter was handed, which lives in its caller's frame: the
    /// call may carry `tail`.
    TailForwarding,
    /// The call may not carry `tail`.
    Refused(FrameNeed),
}

/// What still needs this function's frame once the callee has started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameNeed {
    /// An argument may point into the frame, which a `tail` call releases before
    /// the callee reads it.
    Argument {
        /// Position of the first such argument, from zero.
        index: usize,
    },
    /// The call may raise. The check that follows it runs in this frame, and so
    /// does the failure record a callee may be handed.
    ExceptionCheck,
}

/// Whether a returned call may leave an exception to check for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Raises {
    /// Its callee is proven to let none out.
    Never,
    /// Its callee may, or nothing names it.
    Maybe,
}

impl TailVerdict {
    /// The verdict for `call`, the payload of a `return`, in a function whose
    /// read-only parameters `is_read_only_param` says.
    pub(super) fn of(
        call: &HirCallExpr,
        raises: Raises,
        is_read_only_param: impl Fn(ParamId) -> bool,
    ) -> Self {
        let mut forwarding = false;
        for (index, reach) in call.argument_reaches(is_read_only_param).enumerate() {
            match reach {
                ArgumentReach::ByValueScalar => {}
                ArgumentReach::CallersStorage => forwarding = true,
                ArgumentReach::ThisFrame => {
                    return TailVerdict::Refused(FrameNeed::Argument { index });
                }
            }
        }
        match (raises, forwarding) {
            (Raises::Maybe, _) => TailVerdict::Refused(FrameNeed::ExceptionCheck),
            (Raises::Never, true) => TailVerdict::TailForwarding,
            (Raises::Never, false) => TailVerdict::Tail,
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
