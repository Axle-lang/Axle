//! Interval transfer functions — the monotone arithmetic (`+ − × ÷ % & | ^ <<
//! >>`, negation) and the narrowing (`▽`-dual) / branch-narrowing refinements.
//!
//! A second `impl Interval` block, split from the domain's lattice core in
//! `mod.rs` to keep each file focused. Rides the parent's saturating endpoint
//! helpers (`sat_*`) so no operation can wrap or overflow silently.

use super::*;

impl Interval {
    /// Interval narrowing `old △ new` — the descending-chain dual of
    /// [`Interval::widen`] that *recovers* the precision a widening threw away.
    /// An endpoint the widening pushed out to ∓∞ may move back inward to `new`'s
    /// endpoint; a finite endpoint stays put, so the descending sequence
    /// terminates (a step can only turn an infinity finite, never the reverse,
    /// and there are two of them). Sound: the result stays ⊒ `self ⊓ new`, so it
    /// never drops a value the true fixpoint keeps.
    pub fn narrow(self, new: Interval) -> Interval {
        match (self, new) {
            (Interval::Empty, _) | (_, Interval::Empty) => Interval::Empty,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d }) => {
                Interval::range(
                    if a == NEG_INF { c } else { a },
                    if b == POS_INF { d } else { b },
                )
            }
        }
    }

    /// Refine `self` on the edge where `self < y` holds for some `y ∈ bound`:
    /// keep only the values below `bound`'s upper endpoint (`x < bound.hi`, i.e.
    /// `x <= bound.hi - 1`). Sound — no `x` with a satisfying witness is dropped
    /// — and never wider than `self` (it meets a half-line into it).
    pub fn narrow_lt(self, bound: Interval) -> Interval {
        match bound {
            Interval::Empty => Interval::Empty,
            Interval::Range { hi, .. } => self.meet(Interval::Range {
                lo: NEG_INF,
                hi: sat_sub(hi, 1),
            }),
        }
    }

    /// Refine `self` on the edge where `self <= y` for some `y ∈ bound`: keep
    /// only `x <= bound.hi`. The `<=` sibling of [`Interval::narrow_lt`].
    pub fn narrow_le(self, bound: Interval) -> Interval {
        match bound {
            Interval::Empty => Interval::Empty,
            Interval::Range { hi, .. } => self.meet(Interval::Range { lo: NEG_INF, hi }),
        }
    }

    /// Refine `self` on the edge where `self > y` for some `y ∈ bound`: keep
    /// only the values above `bound`'s lower endpoint (`x > bound.lo`, i.e.
    /// `x >= bound.lo + 1`).
    pub fn narrow_gt(self, bound: Interval) -> Interval {
        match bound {
            Interval::Empty => Interval::Empty,
            Interval::Range { lo, .. } => self.meet(Interval::Range {
                lo: sat_add(lo, 1),
                hi: POS_INF,
            }),
        }
    }

    /// Refine `self` on the edge where `self >= y` for some `y ∈ bound`: keep
    /// only `x >= bound.lo`. The `>=` sibling of [`Interval::narrow_gt`].
    pub fn narrow_ge(self, bound: Interval) -> Interval {
        match bound {
            Interval::Empty => Interval::Empty,
            Interval::Range { lo, .. } => self.meet(Interval::Range { lo, hi: POS_INF }),
        }
    }

    /// Refine `self` on the edge where `self == y` for some `y ∈ bound` — the
    /// intersection [`Interval::meet`], since `x` must lie in both.
    pub fn narrow_eq(self, bound: Interval) -> Interval {
        self.meet(bound)
    }

    /// Refine `self` on the edge where `self != y` for some `y ∈ bound`. An
    /// interval carries no hole, so this tightens only when `bound` is a
    /// singleton `[c, c]` sitting on one of `self`'s endpoints — then `c` is
    /// peeled off that end. A wider `bound`, or `c` in `self`'s interior, leaves
    /// `self` untouched. Sound: a peeled `c` is the one value that *fails* the
    /// disequality against the sole `y = c`, never a value that satisfies it.
    pub fn narrow_ne(self, bound: Interval) -> Interval {
        match (self, bound) {
            (Interval::Empty, _) | (_, Interval::Empty) => Interval::Empty,
            (Interval::Range { lo, hi }, Interval::Range { lo: c, hi: d }) => {
                if c != d {
                    return Interval::Range { lo, hi };
                }
                match (lo == c, hi == c) {
                    (true, true) => Interval::Empty,
                    (true, false) => Interval::range(sat_add(c, 1), hi),
                    (false, true) => Interval::range(lo, sat_sub(c, 1)),
                    (false, false) => Interval::Range { lo, hi },
                }
            }
        }
    }

    /// `self + other`, saturating each endpoint to ∓∞ on i128 overflow.
    /// Named (not `std::ops::Add`) to read alongside the other lattice ops
    /// `join` / `meet` / `widen`.
    #[allow(clippy::should_implement_trait)]
    pub fn add(self, other: Interval) -> Interval {
        self.pointwise(other, sat_add, sat_add)
    }

    /// `self - other`.
    #[allow(clippy::should_implement_trait)]
    pub fn sub(self, other: Interval) -> Interval {
        // [a,b] - [c,d] = [a-d, b-c].
        match (self, other) {
            (Interval::Empty, _) | (_, Interval::Empty) => Interval::Empty,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d }) => {
                Interval::range(sat_sub(a, d), sat_sub(b, c))
            }
        }
    }

    /// Unary negation `-self` = `[-hi, -lo]`.
    #[allow(clippy::should_implement_trait)]
    pub fn neg(self) -> Interval {
        match self {
            Interval::Empty => Interval::Empty,
            Interval::Range { lo, hi } => Interval::range(sat_neg(hi), sat_neg(lo)),
        }
    }

    /// `self * other` — the min/max of the four endpoint products.
    #[allow(clippy::should_implement_trait)]
    pub fn mul(self, other: Interval) -> Interval {
        match (self, other) {
            (Interval::Empty, _) | (_, Interval::Empty) => Interval::Empty,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d }) => {
                let ps = [sat_mul(a, c), sat_mul(a, d), sat_mul(b, c), sat_mul(b, d)];
                let lo = ps.iter().copied().min().unwrap_or(NEG_INF);
                let hi = ps.iter().copied().max().unwrap_or(POS_INF);
                Interval::range(lo, hi)
            }
        }
    }

    /// `self & mask` for a **constant** `mask`. A non-negative mask bounds the
    /// result to `[0, mask]` (every set bit is within `mask`), the exact fact a
    /// power-of-two-sized hash table's `slot = h & (cap-1)` relies on. A
    /// negative mask is not bounded this way → ⊤.
    pub fn and_mask(self, mask: i128) -> Interval {
        if self.is_empty() {
            return Interval::Empty;
        }
        if mask >= 0 {
            Interval::range(0, mask)
        } else {
            Interval::top()
        }
    }

    /// `self % c` for a **constant non-zero** `c`. When the dividend is proven
    /// non-negative the result is `[0, |c|-1]`; otherwise the signed remainder
    /// spans `[-(|c|-1), |c|-1]`. `c == 0` yields ⊤ (the caller keeps the guard).
    pub fn rem_const(self, c: i128) -> Interval {
        if self.is_empty() {
            return Interval::Empty;
        }
        if c == 0 {
            return Interval::top();
        }
        // A ±∞ "constant" divisor is a degenerate abstract value (`NEG_INF`
        // *is* `i128::MIN`, whose `.abs()` overflows) with no finite modulus
        // bound: the remainder is unbounded. Non-negative dividend ⇒ `[0, +∞]`,
        // otherwise ⊤ — both sound supersets.
        if c == NEG_INF || c == POS_INF {
            return if self.is_nonneg() {
                Interval::nonneg_upto(POS_INF)
            } else {
                Interval::top()
            };
        }
        let m = (c.abs()).saturating_sub(1);
        if self.is_nonneg() {
            Interval::range(0, m)
        } else {
            Interval::range(sat_neg(m), m)
        }
    }

    /// `self % divisor` for an **arbitrary** divisor interval. A constant
    /// non-zero divisor defers to the tighter [`Self::rem_const`]. Otherwise
    /// the two's-complement signed remainder follows the dividend's sign and
    /// never exceeds it in magnitude (`a >= 0 ⇒ a % b ∈ [0, a]`), so a
    /// non-negative dividend yields `[0, hi]` regardless of the divisor's sign
    /// or width; a possibly-negative dividend is ⊤ (the caller keeps the
    /// guard). A zero divisor is UB the `div_guard` analysis handles
    /// separately — the value bound here stays sound either way.
    pub fn rem_by(self, divisor: Interval) -> Interval {
        if self.is_empty() || divisor.is_empty() {
            return Interval::Empty;
        }
        if let Interval::Range { lo, hi } = divisor {
            if lo == hi && lo != 0 {
                return self.rem_const(lo);
            }
        }
        match self {
            Interval::Range { lo, hi } if lo >= 0 => Interval::nonneg_upto(hi),
            _ => Interval::top(),
        }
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

    /// `self / other` — truncated (toward-zero) integer division. Conservative:
    /// truncated division by any non-zero `y` never grows magnitude
    /// (`|x / y| <= |x|`), so the dividend's own magnitude bounds the quotient;
    /// when the divisor keeps one definite sign the quotient's sign is pinned
    /// too, and a straddling operand widens to `[-mag, mag]`. A zero in the
    /// divisor is the caller's `div_guard` responsibility (it is simply absent
    /// from the value set here), and the `INT_MIN / -1` overflow cannot arise in
    /// the i128 endpoint arithmetic (every finite value's magnitude fits with
    /// headroom — the sentinel-aware [`mag_bound`] never bare-negates).
    #[allow(clippy::should_implement_trait)]
    pub fn div(self, other: Interval) -> Interval {
        match (self, other) {
            (Interval::Empty, _) | (_, Interval::Empty) => Interval::Empty,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d }) => {
                let m = mag_bound(a, b);
                let dividend_nonneg = a >= 0;
                let dividend_nonpos = b <= 0;
                let divisor_pos = c >= 1;
                let divisor_neg = d <= -1;
                match (dividend_nonneg, dividend_nonpos, divisor_pos, divisor_neg) {
                    // Matching signs (nonneg/pos, nonpos/neg) ⇒ nonneg quotient.
                    (true, _, true, _) | (_, true, _, true) => Interval::range(0, m),
                    // Opposing signs ⇒ nonpos quotient.
                    (true, _, _, true) | (_, true, true, _) => Interval::range(sat_neg(m), 0),
                    // Either operand straddles zero ⇒ the sign is undetermined.
                    _ => Interval::range(sat_neg(m), m),
                }
            }
        }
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
        match self {
            Interval::Empty => Interval::Empty,
            Interval::Range { lo, hi } if lo >= 0 && (0..POS_INF).contains(&mask) => {
                let hi_bound = if hi == POS_INF {
                    POS_INF
                } else {
                    all_ones_cover(hi | mask)
                };
                Interval::range(lo.max(mask), hi_bound)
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

    /// Apply a symmetric pointwise endpoint op (used for the monotone-in-both
    /// cases: `add`). `lo_op`/`hi_op` combine the low and high endpoints.
    fn pointwise(
        self,
        other: Interval,
        lo_op: fn(i128, i128) -> i128,
        hi_op: fn(i128, i128) -> i128,
    ) -> Interval {
        match (self, other) {
            (Interval::Empty, _) | (_, Interval::Empty) => Interval::Empty,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d }) => {
                Interval::range(lo_op(a, c), hi_op(b, d))
            }
        }
    }
}
