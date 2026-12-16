//! The Mersenne divisor and the dividend window where the single-subtract fold
//! is exact.
//!
//! Entry: the literal on the right of a `%` and the integer kind it is computed
//! in. Exit: the shift count `k` of `M = 2^k - 1` or the premise the literal
//! lacks, and the yes/no of whether an interval `range` proved for the dividend
//! lies inside the window the fold is exact on.

use axle_common::IntKind;
use axle_interval::Interval;

/// Smallest `k` worth folding. `M = 1` (`k = 1`) is a remainder by one, which is
/// zero for every dividend and has no reduction to speed up.
pub(super) const MIN_MERSENNE_SHIFT: u32 = 2;

/// The widest exponent `2k` whose power of two still fits the `i128` the bounds
/// are computed in. A window needing more is wider than any dividend a machine
/// integer can hold, so it is reported as unbounded.
const MAX_WINDOW_EXPONENT: u32 = 126;

/// A divisor `M = 2^k - 1` with `k >= 2`, the shape the fold applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MersenneDivisor {
    value: i128,
    shift: u32,
}

/// The premise a literal lacks to be a divisor the fold applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DivisorRefusal {
    /// One more than the literal is not a power of two, or is not representable.
    NotOneLessThanAPowerOfTwo,
    /// The literal is `2^shift - 1` with a shift under `MIN_MERSENNE_SHIFT`.
    ShiftBelowMinimum { shift: u32 },
    /// The literal is `2^shift - 1` with a shift the dividend's width cannot
    /// express.
    ShiftOutsideWidth { shift: u32 },
}

impl MersenneDivisor {
    /// The divisor `literal` names in `kind`, or the premise it lacks.
    ///
    /// The shift must be strictly inside the width: `x >> k` by the full width
    /// is not a shift the hardware defines.
    pub(super) fn of_literal(literal: i128, kind: IntKind) -> Result<Self, DivisorRefusal> {
        let successor = literal
            .checked_add(1)
            .and_then(|next| u128::try_from(next).ok())
            .filter(|next| next.is_power_of_two());
        let Some(successor) = successor else {
            return Err(DivisorRefusal::NotOneLessThanAPowerOfTwo);
        };
        let shift = successor.trailing_zeros();
        if shift < MIN_MERSENNE_SHIFT {
            return Err(DivisorRefusal::ShiftBelowMinimum { shift });
        }
        if shift >= kind.bits() {
            return Err(DivisorRefusal::ShiftOutsideWidth { shift });
        }
        Ok(MersenneDivisor {
            value: literal,
            shift,
        })
    }

    /// `M`.
    pub(super) fn value(self) -> i128 {
        self.value
    }

    /// `k`: the width of the low part `x & M` and the shift that isolates the
    /// high part.
    pub(super) fn shift(self) -> u32 {
        self.shift
    }

    /// The largest dividend `B` for which `(x & M) + (x >> k)` followed by one
    /// conditional subtract of `M` equals `x % M`, which is `2^(2k) - 2`.
    ///
    /// Writing `x = h * 2^k + l` with `l = x & M`, `x == h + l (mod M)` because
    /// `2^k == 1`. One subtract reduces a sum in `[0, 2M - 1]` exactly, so the
    /// fold is exact while `h + l <= 2M - 1`. For `h <= M - 1` that holds for
    /// every `l <= M`. At `h = M` it holds while `l <= M - 1` and fails at
    /// `l = M`, where the sum is `2M` and the subtract leaves `M` instead of
    /// `0`. That first failure is `x = M * 2^k + M = 2^(2k) - 1`.
    pub(super) fn largest_exact_dividend(self) -> i128 {
        match self.shift.checked_mul(2) {
            Some(exponent) if exponent <= MAX_WINDOW_EXPONENT => (1i128 << exponent) - 2,
            Some(_) | None => i128::MAX,
        }
    }

    /// Whether a dividend proven inside `proven` is on the exact side of the
    /// fold in `kind`: never negative, no larger than
    /// [`Self::largest_exact_dividend`], and with an intermediate sum the type
    /// holds without wrapping.
    ///
    /// The interval is met with the type's window first: a range analysis
    /// models the mathematical integer, and a value of `kind` cannot leave the
    /// window. A negative dividend is refused whatever its magnitude, because
    /// `%` truncates toward zero and the mask and shift do not.
    pub(super) fn admits(self, proven: Interval, kind: IntKind) -> bool {
        let Interval::Range { lo, hi } = proven.meet(Interval::of_kind(kind)) else {
            return false;
        };
        lo >= 0 && hi <= self.largest_exact_dividend() && self.largest_sum(hi) <= kind.max()
    }

    /// An upper bound of `(x & M) + (x >> k)` over `0 <= x <= hi`: the low part
    /// is at most `min(hi, M)` and the high part at most `hi >> k`. No single
    /// value need reach both, so this may exceed the true maximum, never fall
    /// under it.
    fn largest_sum(self, hi: i128) -> i128 {
        hi.min(self.value) + (hi >> self.shift)
    }
}
