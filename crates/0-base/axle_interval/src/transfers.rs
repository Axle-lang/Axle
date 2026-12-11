//! Interval transfer functions — the monotone arithmetic (`+ − × ÷ % & | ^ <<
//! >>`, negation) and the narrowing (`▽`-dual) / branch-narrowing refinements.
//!
//! A second `impl Interval` block, split from the domain's lattice core in
//! `lattice.rs` to keep each file focused. Rides the saturating helpers of
//! `endpoint.rs` (`sat_*`) so no operation can wrap or overflow silently.

use crate::endpoint::{mag_bound, max_remainder, sat_add, sat_mul, sat_neg, sat_sub};
use crate::lattice::{Interval, NEG_INF, POS_INF};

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

    /// The smaller of two values, one from each interval: `[min(a, c), min(b, d)]`.
    /// `min` is monotone in both arguments, so the endpoints alone decide it, and
    /// an infinite endpoint needs no case — `min(x, +inf)` is `x`, `min(x, -inf)`
    /// is `-inf`. ⊥ in either operand yields ⊥: no pair exists to take a minimum of.
    pub fn min_with(self, other: Interval) -> Interval {
        self.pointwise(other, i128::min, i128::min)
    }

    /// The larger of two values, one from each interval: `[max(a, c), max(b, d)]`.
    /// The [`Interval::min_with`] mirror.
    pub fn max_with(self, other: Interval) -> Interval {
        self.pointwise(other, i128::max, i128::max)
    }

    /// `self % c` for a **constant non-zero** `c`. When the dividend is proven
    /// non-negative the result is `[0, min(hi, |c|-1)]`; otherwise the signed remainder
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
        match self {
            // The remainder of a non-negative dividend never exceeds it.
            Interval::Range { lo, hi } if lo >= 0 => Interval::range(0, hi.min(m)),
            Interval::Range { .. } | Interval::Empty => Interval::range(sat_neg(m), m),
        }
    }

    /// `self % divisor` for an **arbitrary** divisor interval. A constant
    /// non-zero divisor defers to the tighter [`Self::rem_const`]. Otherwise
    /// the two's-complement signed remainder follows the dividend's sign, never
    /// exceeds it in magnitude (`a >= 0 ⇒ a % b ∈ [0, a]`) and is below the
    /// largest divisor magnitude `M` (`|a % b| ≤ M − 1`): a non-negative
    /// dividend yields `[0, min(hi, M − 1)]`, a possibly-negative one
    /// `[−(M − 1), M − 1]` capped by its own magnitude. A divisor that is
    /// exactly zero has no such `M`, so only the dividend's own bound is left.
    /// A zero divisor is UB the `div_guard` analysis handles separately — the
    /// value bound here stays sound either way.
    pub fn rem_by(self, divisor: Interval) -> Interval {
        match (self, divisor) {
            (Interval::Empty, _) | (_, Interval::Empty) => Interval::Empty,
            (_, Interval::Range { lo, hi }) if lo == hi && lo != 0 => self.rem_const(lo),
            (_, Interval::Range { lo, hi }) => self.remainder_below(max_remainder(lo, hi)),
        }
    }

    /// The remainders of `self` when no remainder exceeds `below` in magnitude.
    /// The sign follows the dividend, so a remainder is never past the
    /// dividend's own end on either side.
    fn remainder_below(self, below: i128) -> Interval {
        let Interval::Range { lo, hi } = self else {
            return Interval::Empty;
        };
        let ceiling = match hi > 0 {
            true => hi.min(below),
            false => 0,
        };
        let floor = match lo >= 0 {
            true => 0,
            false => lo.max(sat_neg(below)),
        };
        Interval::range(floor, ceiling)
    }

    /// `self / other` — truncated (toward-zero) integer division.
    ///
    /// Exact on the endpoints whenever the divisor excludes zero and every
    /// endpoint is finite: the real quotient over a box whose divisor keeps one
    /// sign attains its extremes at the corners, and truncation is monotone
    /// non-decreasing, so `min`/`max` of the four corner quotients *is* the
    /// quotient's range. `[100, 200] / [4, 4]` is `[25, 50]`, not `[0, 200]`.
    ///
    /// The magnitude bound is the fallback, not the answer: truncated division
    /// by any non-zero `y` never grows magnitude (`|x / y| <= |x|`), so the
    /// dividend's own magnitude bounds the quotient, with the sign pinned
    /// wherever both operands keep one. That is what an infinite endpoint or a
    /// divisor straddling zero falls back to — the direction that loses
    /// precision, never soundness.
    ///
    /// A zero divisor **traps**, so no value it would have produced is in the
    /// result set: [`peel_zero_divisor`] removes it before either bound is
    /// computed, which is what lets `[0, 100] / [0, 5]` stay non-negative
    /// instead of widening to `[-100, 100]` on a divisor that is only *possibly*
    /// zero. Discharging the trap is the caller's `div_guard` business; ignoring
    /// it here would be the same claim made twice, inconsistently.
    ///
    /// The `INT_MIN / -1` overflow cannot arise in the i128 endpoint arithmetic:
    /// every finite value of a source-level integer type divides with headroom,
    /// and the sentinel-aware [`mag_bound`] never bare-negates.
    #[allow(clippy::should_implement_trait)]
    pub fn div(self, other: Interval) -> Interval {
        match (self, peel_zero_divisor(other)) {
            (Interval::Empty, _) | (_, Interval::Empty) => Interval::Empty,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d }) => {
                div_corners(a, b, c, d).unwrap_or_else(|| div_by_magnitude(a, b, c, d))
            }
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

/// Drop the trapping `0` from a divisor's value set. A division by zero produces
/// no value, so a divisor of `[0, d]` bounds the quotient exactly as `[1, d]`
/// does; `[0, 0]` produces nothing at all (⊥). A divisor straddling zero keeps
/// its shape — the remaining set is not contiguous, and an interval that
/// pretended otherwise would claim a sign neither half has.
fn peel_zero_divisor(divisor: Interval) -> Interval {
    match divisor {
        Interval::Range { lo: 0, hi: 0 } => Interval::Empty,
        Interval::Range { lo: 0, hi } => Interval::range(1, hi),
        Interval::Range { lo, hi: 0 } => Interval::range(lo, -1),
        other => other,
    }
}

/// The exact quotient range from the four corner quotients, or `None` when the
/// box does not admit one: an infinite endpoint (no corner to divide) or a
/// divisor that includes zero (the quotient is undefined for a member of the
/// box, so no bound over it is meaningful).
///
/// `c >= 1` or `d <= -1` is exactly "the divisor excludes zero", and it is also
/// what makes every corner divisor non-zero — the two divisions below cannot
/// trap.
fn div_corners(a: i128, b: i128, c: i128, d: i128) -> Option<Interval> {
    if [a, b, c, d].iter().any(|v| !is_finite(*v)) {
        return None;
    }
    if !(c >= 1 || d <= -1) {
        return None;
    }
    let qs = [a / c, a / d, b / c, b / d];
    let lo = qs.iter().copied().min()?;
    let hi = qs.iter().copied().max()?;
    Some(Interval::range(lo, hi))
}

/// The magnitude fallback: `|x / y| <= |x|` for any non-zero `y`, with the sign
/// pinned wherever both operands keep one. Reached only for an infinite endpoint
/// or a divisor straddling zero — [`peel_zero_divisor`] has already run, so a
/// divisor that merely *touched* zero arrives here with a definite sign.
fn div_by_magnitude(a: i128, b: i128, c: i128, d: i128) -> Interval {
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

/// Neither ∓∞ sentinel — the precondition every endpoint arithmetic here needs
/// before it may divide.
fn is_finite(v: i128) -> bool {
    v != NEG_INF && v != POS_INF
}
