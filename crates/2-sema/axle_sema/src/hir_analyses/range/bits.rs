//! Which kernel interval transfer a bitwise operation uses.
//!
//! One arm of [`super::eval`]'s routing match, split out because it is a table
//! rather than a step: six operators, each naming the kernel transfer that
//! bounds it and the premise that transfer needs. Nothing here evaluates —
//! the operands arrive already evaluated, so this file holds only the mapping
//! from `BitOp` to a bound.
//!
//! Every arm that cannot state a premise answers ⊤, which is the wider bound
//! and the direction index elision needs: a bound tighter than reality would
//! license eliding a guard the value requires.

use axle_hir::{BitOp, HirBitBinary};
use axle_sema_kernel::interval::Interval;

use crate::hir_analyses::range::tyrange::fit_or_top;

/// The interval of `l <op> r`, where `l` and `r` are the operands' already
/// evaluated intervals and `self_ty_range` the result type's value window.
pub(super) fn bit_binary(
    b: &HirBitBinary,
    l: Interval,
    r: Interval,
    self_ty_range: Option<Interval>,
) -> Interval {
    match b.op {
        // `x & maskLit` / `maskLit & x`: only a **non-negative**
        // constant mask bounds the result to `[0, mask]`. A negative
        // mask (sign bit set, e.g. `x & -8`) leaves the high bits
        // through, so `[0, mask]` is nonsensical (an inverted range);
        // fall back to ⊤. This mirrors the `m >= 0` guard the
        // `ThresholdCollector` already applies to the same op, so the
        // two never disagree — the safe direction, since an inverted
        // interval could vacuously "fit" an index and wrongly elide it.
        BitOp::And => match (b.rhs.as_int_literal(), b.lhs.as_int_literal()) {
            (Some(m), _) if m >= 0 => l.and_mask(m as i128),
            (_, Some(m)) if m >= 0 => r.and_mask(m as i128),
            _ => Interval::top(),
        },
        // `x << k` is `x * 2^k`, which wraps: bound it only when the
        // shifted interval still fits the result type.
        BitOp::Shl => match b.rhs.as_int_literal() {
            Some(k) if (0..127).contains(&k) => fit_or_top(l.shl_const(k as u32), self_ty_range),
            _ => Interval::top(),
        },
        // `|` and `^` over two non-negative operands set no bit above
        // the top bit of `hi | hi`, and neither needs a literal to say
        // so — the kernel carries the bound for two intervals.
        BitOp::Or => l.bitor(r),
        BitOp::Xor => l.bitxor(r),
        // `x >> k` is floor division by `2^k`: exact on the endpoints
        // for either sign, so it needs no non-negativity premise.
        BitOp::Shr => match b.rhs.as_int_literal() {
            Some(k) if (0..127).contains(&k) => l.shr(k as u32),
            _ => Interval::top(),
        },
        // `x >>> k` is the *logical* shift. It coincides with the
        // arithmetic one only on a non-negative operand; on a negative
        // one it yields a large positive value the shift transfer does
        // not describe, so that stays ⊤.
        BitOp::Ushr => match (b.rhs.as_int_literal(), l.is_nonneg() && !l.is_empty()) {
            (Some(k), true) if (0..127).contains(&k) => l.shr(k as u32),
            _ => Interval::top(),
        },
    }
}
