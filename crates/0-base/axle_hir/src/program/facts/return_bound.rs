//! `HirReturnBound` — a function's conditional return summary.

use axle_sema_kernel::interval::Interval;

/// One function's conditional return summary: what it returns, and the premise
/// that makes the answer true.
///
/// The premise applies to **every** integer parameter rather than one per
/// position: the shapes this serves carry a single value of interest (a seed, an
/// accumulator), and per-parameter premises would have to be matched positionally
/// at the call site — one more thing to get wrong, for no measured gain.
///
/// Both halves are needed to use it. A result without its premise is a claim about
/// nothing, and `range` refuses the summary unless every integer argument it can
/// see sits inside `premise`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HirReturnBound {
    /// The interval every integer parameter must be proven within.
    pub premise: Interval,
    /// What the return value is then proven within.
    pub result: Interval,
}
