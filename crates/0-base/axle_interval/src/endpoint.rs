//! Arithmetic on one endpoint of an interval.
//!
//! An endpoint is an `i128` or one of the two ∓∞ sentinels, and the sentinels
//! are the type's own extremes: a plain operator on them wraps or overflows.
//! Every helper here saturates and keeps an infinity absorbing, so a transfer
//! built from them widens a bound it cannot represent instead of inventing one.
//!
//! Entry: any `i128`, sentinels included. Exit: an `i128`, saturated to a
//! sentinel when the exact result leaves the type.

use crate::lattice::{NEG_INF, POS_INF};

/// Saturating add that keeps ∓∞ absorbing.
pub fn sat_add(x: i128, y: i128) -> i128 {
    if x == NEG_INF || y == NEG_INF {
        return NEG_INF;
    }
    if x == POS_INF || y == POS_INF {
        return POS_INF;
    }
    x.saturating_add(y)
}

/// Saturating subtraction that keeps ∓∞ absorbing.
pub fn sat_sub(x: i128, y: i128) -> i128 {
    sat_add(x, sat_neg(y))
}

pub(crate) fn sat_neg(x: i128) -> i128 {
    match x {
        NEG_INF => POS_INF,
        POS_INF => NEG_INF,
        v => v.saturating_neg(),
    }
}

/// Saturating multiply with ∓∞ absorbing (sign-aware for the infinities).
pub(crate) fn sat_mul(x: i128, y: i128) -> i128 {
    let is_inf = |v: i128| v == NEG_INF || v == POS_INF;
    if is_inf(x) || is_inf(y) {
        if x == 0 || y == 0 {
            return 0;
        }
        let neg = (x < 0) ^ (y < 0);
        return if neg { NEG_INF } else { POS_INF };
    }
    x.saturating_mul(y)
}

/// The largest remainder magnitude a divisor in `[lo, hi]` allows: one below
/// its largest magnitude, unbounded when that is, and unbounded for a divisor of
/// exactly zero (which has no remainder to bound).
pub(crate) fn max_remainder(lo: i128, hi: i128) -> i128 {
    match mag_bound(lo, hi) {
        0 | POS_INF => POS_INF,
        magnitude => magnitude - 1,
    }
}

/// The largest magnitude `|x|` any `x ∈ [lo, hi]` can take, saturating an
/// infinite endpoint to `+∞`. Sentinel-aware: [`NEG_INF`] *is* `i128::MIN`,
/// whose bare `.abs()` overflows, so the sentinels short-circuit before any
/// negate.
pub(crate) fn mag_bound(lo: i128, hi: i128) -> i128 {
    abs_sat(lo).max(abs_sat(hi))
}

/// `|x|`, mapping either infinity to `+∞` and saturating so `i128::MIN` cannot
/// overflow a plain negate.
pub(crate) fn abs_sat(x: i128) -> i128 {
    match x {
        NEG_INF | POS_INF => POS_INF,
        v => v.saturating_abs(),
    }
}

/// The magnitude bits of an `i128` (all but the sign bit): a shift by this many
/// or more has left the type's precision, and `1 << I128_VALUE_BITS` is the sign
/// bit itself.
pub(crate) const I128_VALUE_BITS: u32 = 127;

/// Whether `count` is a shift count inside the `i128` value width.
pub(crate) fn is_shift_count(count: i128) -> bool {
    (0..i128::from(I128_VALUE_BITS)).contains(&count)
}

/// Arithmetic right shift of an endpoint, saturating the shift amount to the
/// i128 width and keeping ∓∞ absorbing. Floors toward −∞ (signed `>>`).
pub(crate) fn sat_shr(x: i128, s: u32) -> i128 {
    match x {
        NEG_INF => NEG_INF,
        POS_INF => POS_INF,
        v => v >> s.min(I128_VALUE_BITS),
    }
}

/// The smallest all-ones value `2^k - 1` covering the non-negative bound `v`:
/// every value in `[0, v]` fits under it, so a bitwise OR / XOR of operands
/// bounded by `v` cannot exceed it. Saturates to `+∞` from `2^126` up, where
/// `1 << bits` would reach the sign bit.
pub(crate) fn all_ones_cover(v: i128) -> i128 {
    if v <= 0 {
        return 0;
    }
    let bits = 128 - v.leading_zeros();
    if bits >= I128_VALUE_BITS {
        POS_INF
    } else {
        (1i128 << bits) - 1
    }
}
