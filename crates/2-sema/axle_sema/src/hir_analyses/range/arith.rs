//! Which kernel interval transfer an arithmetic operator uses.
//!
//! The sibling of [`super::bits`], and the reason both exist: the range analysis
//! has **two** evaluators — [`super::eval`], which threads writes and stamps, and
//! [`super::eval_pure`], which reads a loop bound or a guard's right-hand side.
//! Each used to restate this table, and they diverged: `Div` answered ⊤ in one
//! and a bound in the other, and `Mod` bounded a variable divisor in one and not
//! the other. A loop whose guard is read by one evaluator and whose body is read
//! by the other then carries two different ranges for one value.
//!
//! So the table lives once and both call it. What stays in `eval` is what only
//! `eval` does: recording the non-negativity of a division's operands.
//!
//! Every arm names the premise its transfer needs. The three that can **wrap**
//! (`+ − ×`) are confined to the result type: over-approximating the *math* value
//! is not over-approximating the *concrete* one, because Axle integers wrap, and
//! a bound that excludes the value it bounds would license eliding a guard the
//! value requires.

use axle_hir::ArithOp;
use axle_sema_kernel::interval::Interval;

use crate::hir_analyses::range::tyrange::fit_or_top;

/// The interval of `l <op> r`, where `l` and `r` are the operands' already
/// evaluated intervals and `self_ty_range` the result type's value window.
pub(super) fn arith_binary(
    op: ArithOp,
    l: Interval,
    r: Interval,
    self_ty_range: Option<Interval>,
) -> Interval {
    match op {
        // `+ - *` wrap in two's complement, so the math interval is a
        // sound value bound only when it wholly fits the result type.
        ArithOp::Add => fit_or_top(l.add(r), self_ty_range),
        ArithOp::Sub => fit_or_top(l.sub(r), self_ty_range),
        ArithOp::Mul => fit_or_top(l.mul(r), self_ty_range),
        // `x % d`: the remainder magnitude is `< |d|` and follows the
        // dividend's sign, so it fits the operand type (never wraps) and
        // is non-negative when `x` is — regardless of whether `d` is a
        // literal (tighter `[0, |d|-1]`) or a variable like `size64`
        // (`[0, hi_x]`, the fact that unlocks the LCG read loop).
        ArithOp::Mod => l.rem_by(r),
        // `x / d` divides the endpoints when `d` excludes zero, so a
        // quotient is bounded by what it *is* (`[0, 399998]`) and not
        // merely by the dividend (`[0, 159999200001]`). Clamped like
        // `+ − × <<` for the one signed division that does not fit its
        // type: `INT_MIN / -1`.
        ArithOp::Div => fit_or_top(l.div(r), self_ty_range),
    }
}
