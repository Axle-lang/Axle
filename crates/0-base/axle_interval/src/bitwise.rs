//! Bitwise and shift transfer functions for [`Interval`].
//!
//! A third `impl Interval` block, sitting beside the arithmetic in
//! `transfers.rs` under the rule that splits both from the lattice core: one
//! family per file. The family is cohesive — every member reasons about *which bits a result
//! can carry* rather than about magnitudes.
//!
//! Each operation takes **intervals**, including the two a caller might expect to
//! need a constant for: the mask ([`Interval::bitand`]) and the shift count
//! ([`Interval::shl_by`] / [`Interval::shr_by`] / [`Interval::ushr_by`]). The
//! constant forms are projections of those, not separate derivations, so a bound
//! has one definition whatever the operand's spelling — and a caller never has to
//! ask whether an operand is written as a literal to get the tighter answer.

use axle_common::IntKind;

use crate::endpoint::{all_ones_cover, is_shift_count, sat_shr, I128_VALUE_BITS};
use crate::lattice::{Interval, NEG_INF, POS_INF};

/// The top of `[0, cover]` an OR or XOR of two non-negative operands bounded by
/// `b` and `d` can reach: unbounded when either is, else the all-ones cover.
fn or_cover_hi(b: i128, d: i128) -> i128 {
    match b == POS_INF || d == POS_INF {
        true => POS_INF,
        false => all_ones_cover(b | d),
    }
}

impl Interval {
    /// `self & mask` for a **constant** `mask`. A non-negative mask bounds the
    /// result to `[0, mask]` (every set bit is within `mask`), the exact fact a
    /// power-of-two-sized hash table's `slot = h & (cap-1)` relies on. A
    /// negative mask bounds it only through `self`: a non-negative `self` keeps
    /// `[0, self.hi]`, anything else is ⊤.
    pub fn and_mask(self, mask: i128) -> Interval {
        self.bitand(Interval::constant(mask))
    }

    /// `self & other` — bounded by the **smallest non-negative operand**.
    ///
    /// A bitwise AND with a non-negative value clears every bit above that
    /// value's top set bit and leaves the sign bit clear, so the result lands in
    /// `[0, hi]` of that operand *whatever the other operand is* — negative,
    /// unbounded, unknown. When both operands are non-negative the tighter of the
    /// two bounds wins. When neither is, the two's-complement AND spans ⊤.
    ///
    /// This is why the caller needs no literal: [`Interval::and_mask`] is this
    /// with a singleton operand, and asking "is the mask a literal?" was a
    /// question about the *spelling* of a mask standing in for a question about
    /// its *value*.
    #[allow(clippy::should_implement_trait)]
    pub fn bitand(self, other: Interval) -> Interval {
        if self.is_empty() || other.is_empty() {
            return Interval::Empty;
        }
        let ceiling = |v: Interval| match v {
            Interval::Range { lo, hi } if lo >= 0 => Some(hi),
            _ => None,
        };
        match (ceiling(self), ceiling(other)) {
            (Some(a), Some(b)) => Interval::range(0, a.min(b)),
            (Some(a), None) | (None, Some(a)) => Interval::range(0, a),
            (None, None) => Interval::top(),
        }
    }

    /// The shift counts a shift of a `kind`-wide integer really uses.
    ///
    /// The language takes the count modulo the width (`n & (width − 1)`), so a
    /// count of 9 on an `i8` shifts by 1 and `[7, 9]` covers `{7, 0, 1}`. A
    /// range that wraps past the width, or spans every residue, is the whole
    /// `[0, width − 1]`; an unbounded one cannot be narrowed either.
    ///
    /// [`Interval::shl_by`] / [`Interval::shr_by`] / [`Interval::ushr_by`] take a
    /// count as given and are only sound for one inside the width, so a caller
    /// passes the count through here first.
    pub fn shift_count_in(self, kind: IntKind) -> Interval {
        let width = i128::from(kind.bits());
        let Interval::Range { lo, hi } = self else {
            return Interval::Empty;
        };
        let every_count = Interval::range(0, width - 1);
        if lo == NEG_INF || hi == POS_INF {
            return every_count;
        }
        let spans_every_residue = match hi.checked_sub(lo) {
            Some(span) => span >= width - 1,
            None => true,
        };
        let (first, last) = (lo.rem_euclid(width), hi.rem_euclid(width));
        match spans_every_residue || first > last {
            true => every_count,
            false => Interval::range(first, last),
        }
    }

    /// `self << shift` for a **range** of shift counts.
    ///
    /// A left shift is a multiplication by `2^k`, so a range of counts is a
    /// multiplication by the range of those powers — and [`Interval::mul`] already
    /// takes the extremes over the four corners, saturating rather than wrapping.
    /// A count that is negative, unbounded, or at least the i128 width gives no
    /// power to multiply by, so the answer is ⊤.
    ///
    /// The count is taken as given: a caller narrows it through
    /// [`Interval::shift_count_in`] first, since `shl_by` has no operand width to
    /// reduce it by.
    ///
    /// [`Interval::shl_const`] is this with a singleton count. The caller states
    /// the shift as a value and the algebra stays here: a hand-written version has
    /// to prove for itself that a shifted endpoint did not lose bits, and that
    /// proof is what a saturating i128 multiply makes unnecessary.
    pub fn shl_by(self, shift: Interval) -> Interval {
        match shift {
            Interval::Range { lo, hi } if is_shift_count(lo) && is_shift_count(hi) => {
                self.mul(Interval::range(1i128 << lo, 1i128 << hi))
            }
            _ => Interval::top(),
        }
    }

    /// `self >> shift` (arithmetic) for a **range** of shift counts.
    ///
    /// For one value, `v >> k` is monotone in `k`, so the extremes over a range of
    /// counts sit at its endpoints and the join of the two endpoint shifts covers
    /// every count between them. Exact per count ([`Interval::shr`]), hence sound
    /// over the range, for a count already inside the operand's width, which
    /// [`Interval::shift_count_in`] establishes.
    pub fn shr_by(self, shift: Interval) -> Interval {
        match shift {
            Interval::Range { lo, hi } if is_shift_count(lo) && is_shift_count(hi) => {
                self.shr(lo as u32).join(self.shr(hi as u32))
            }
            _ => Interval::top(),
        }
    }

    /// `self >>> shift` (logical) for a range of shift counts.
    ///
    /// The logical shift coincides with the arithmetic one only above zero; on a
    /// negative value it fills from the sign bit and yields a large positive number
    /// [`Interval::shr_by`] does not describe. So a self that is not provably
    /// non-negative answers ⊤ — and ⊥ is refused rather than answered vacuously,
    /// since `is_nonneg` holds for it.
    pub fn ushr_by(self, shift: Interval) -> Interval {
        // ⊥ is not an illegal operand but an unreachable one, so the answer is ⊥,
        // not ⊤: folding it into the refusal below would turn "this point does not
        // execute" into "this value is unbounded". `is_nonneg` answers `true` for
        // ⊥, so the two must be separated before it is asked.
        if self.is_empty() {
            return Interval::Empty;
        }
        if !self.is_nonneg() {
            return Interval::top();
        }
        self.shr_by(shift)
    }

    /// `self << shift` for a **constant** `shift` below `I128_VALUE_BITS` (127), saturating.
    /// Equivalent to `self * 2^shift`.
    pub fn shl_const(self, shift: u32) -> Interval {
        if shift >= I128_VALUE_BITS {
            // Beyond i128 precision — only 0 stays 0; be conservative.
            return match self {
                Interval::Range { lo: 0, hi: 0 } => Interval::constant(0),
                Interval::Empty => Interval::Empty,
                _ => Interval::top(),
            };
        }
        let factor = 1i128 << shift;
        self.mul(Interval::constant(factor))
    }

    /// `self >> shift` — arithmetic (sign-propagating) right shift, i.e. floor
    /// division by `2^shift`. Floor is monotone increasing and dividing by a
    /// positive power of two is monotone in the dividend, so the transfer is
    /// exact on the endpoints: `[lo >> shift, hi >> shift]`.
    #[allow(clippy::should_implement_trait)]
    pub fn shr(self, shift: u32) -> Interval {
        match self {
            Interval::Empty => Interval::Empty,
            Interval::Range { lo, hi } => Interval::range(sat_shr(lo, shift), sat_shr(hi, shift)),
        }
    }

    /// `self | mask` for a **constant** `mask`. A non-negative dividend OR'd with
    /// a non-negative mask stays in `[max(lo, mask), all-ones]`: every result
    /// carries `mask`'s bits (so `>= mask`) and each original bit (so `>= lo`),
    /// and sets no bit above the top bit of `hi | mask`. A sign bit on either
    /// side makes the two's-complement OR span ⊤.
    pub fn bitor_mask(self, mask: i128) -> Interval {
        self.bitor(Interval::constant(mask))
    }

    /// `self | other` for two non-negative operands: `[max(lo, c), cover(hi | d)]`.
    /// An OR only ever *sets* bits, so no result falls below either operand's own
    /// lower endpoint, and it sets no bit above the top bit of `hi | d`. A sign
    /// bit on either side makes the two's-complement OR span ⊤.
    ///
    /// [`Interval::bitor_mask`] is this with a singleton right operand, not a
    /// second path to the same bound — two derivations of one fact are two places
    /// to fix when the fact moves, and one of them gets missed.
    #[allow(clippy::should_implement_trait)]
    pub fn bitor(self, other: Interval) -> Interval {
        match (self, other) {
            (Interval::Empty, _) | (_, Interval::Empty) => Interval::Empty,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d })
                if a >= 0 && c >= 0 =>
            {
                Interval::range(a.max(c), or_cover_hi(b, d))
            }
            _ => Interval::top(),
        }
    }

    /// `self ^ other` — conservative. Two non-negative operands XOR to a
    /// non-negative result no wider in bits than either, so it lands in
    /// `[0, all-ones]` over the top bit of `self.hi | other.hi`. A sign bit on
    /// either operand spans ⊤.
    #[allow(clippy::should_implement_trait)]
    pub fn bitxor(self, other: Interval) -> Interval {
        match (self, other) {
            (Interval::Empty, _) | (_, Interval::Empty) => Interval::Empty,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d })
                if a >= 0 && c >= 0 =>
            {
                Interval::range(0, or_cover_hi(b, d))
            }
            _ => Interval::top(),
        }
    }
}
