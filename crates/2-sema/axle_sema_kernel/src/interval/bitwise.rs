//! Bitwise and shift transfer functions for [`Interval`].
//!
//! A third `impl Interval` block, split from the arithmetic in `transfers.rs` for
//! the same reason that file was split from the lattice core: one family per
//! file. The family is cohesive — every member reasons about *which bits a result
//! can carry* rather than about magnitudes.
//!
//! Each operation takes **intervals**, including the two a caller might expect to
//! need a constant for: the mask ([`Interval::bitand`]) and the shift count
//! ([`Interval::shl_by`] / [`Interval::shr_by`] / [`Interval::ushr_by`]). The
//! constant forms are projections of those, not separate derivations, so a bound
//! has one definition whatever the operand's spelling — and a caller never has to
//! ask whether an operand is written as a literal to get the tighter answer.

use super::*;

impl Interval {
    /// `self & mask` for a **constant** `mask`. A non-negative mask bounds the
    /// result to `[0, mask]` (every set bit is within `mask`), the exact fact a
    /// power-of-two-sized hash table's `slot = h & (cap-1)` relies on. A
    /// negative mask is not bounded this way → ⊤.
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

    /// `self << shift` for a **range** of shift counts.
    ///
    /// A left shift is a multiplication by `2^k`, so a range of counts is a
    /// multiplication by the range of those powers — and [`Interval::mul`] already
    /// takes the extremes over the four corners, saturating rather than wrapping.
    /// A count that is negative, unbounded, or at least the i128 width gives no
    /// power to multiply by, so the answer is ⊤.
    ///
    /// [`Interval::shl_const`] is this with a singleton count. The caller states
    /// the shift as a value and the algebra stays here: a hand-written version has
    /// to prove for itself that a shifted endpoint did not lose bits, and that
    /// proof is what a saturating i128 multiply makes unnecessary.
    pub fn shl_by(self, shift: Interval) -> Interval {
        match shift {
            Interval::Range { lo, hi } if (0..127).contains(&lo) && (0..127).contains(&hi) => {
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
    /// over the range.
    pub fn shr_by(self, shift: Interval) -> Interval {
        match shift {
            Interval::Range { lo, hi } if (0..127).contains(&lo) && (0..127).contains(&hi) => {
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
        // ⊥ is not an illegal operand, it is an unreachable one: the answer is ⊥,
        // not ⊤. Folding it into the refusal below would turn "this point does
        // not execute" into "this value is unbounded" — the direction that lets a
        // contradiction license a bound, which is what `nonneg_facts` refuses on
        // the analysis side for the same reason. `is_nonneg` answers `true` for ⊥,
        // so the two must be separated before it is asked.
        if self.is_empty() {
            return Interval::Empty;
        }
        if !self.is_nonneg() {
            return Interval::top();
        }
        self.shr_by(shift)
    }

    /// `self << shift` for a **constant** `shift` in `[0, 127]`, saturating.
    /// Equivalent to `self * 2^shift`.
    pub fn shl_const(self, shift: u32) -> Interval {
        if shift >= 127 {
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
                let hi = if b == POS_INF || d == POS_INF {
                    POS_INF
                } else {
                    all_ones_cover(b | d)
                };
                Interval::range(a.max(c), hi)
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
                let hi = if b == POS_INF || d == POS_INF {
                    POS_INF
                } else {
                    all_ones_cover(b | d)
                };
                Interval::range(0, hi)
            }
            _ => Interval::top(),
        }
    }
}
