//! Integer interval lattice — the abstract domain a range analysis rides.
//!
//! Pure, language-agnostic mechanism (L0, R-09): a bounded integer interval
//! `[lo, hi]` with ±∞ endpoints, its lattice operations (join / meet / the
//! **widening** that guarantees a loop fixpoint terminates), and the monotone
//! integer-arithmetic transfer functions (`+ − × & % <<`, negation). `axle_sema`
//! maps HIR expressions onto these and drives them to a fixpoint with
//! [`crate::dataflow`]; the kernel owns the algebra and the convergence, never
//! an Axle type.
//!
//! Endpoints are `i128`, wide enough to hold every `i64` (and narrower) Axle
//! value with headroom, so [`i128::MIN`] / [`i128::MAX`] serve as the `∓∞`
//! sentinels no real value collides with. All arithmetic **saturates** to those
//! sentinels rather than wrapping — an abstract bound that overflows i128 is
//! simply "unbounded on that side", which is sound (a superset of the concrete
//! set).

/// The `−∞` endpoint sentinel.
pub const NEG_INF: i128 = i128::MIN;
/// The `+∞` endpoint sentinel.
pub const POS_INF: i128 = i128::MAX;

/// An abstract integer set: either the empty set (⊥, an unreachable /
/// contradictory state) or a contiguous range `[lo, hi]` with `lo <= hi`
/// (`lo == NEG_INF` / `hi == POS_INF` meaning unbounded on that side; the whole
/// range is ⊤).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Interval {
    /// ⊥ — no concrete value (unreachable code / a contradictory meet).
    Empty,
    /// `[lo, hi]`, invariant `lo <= hi`; `NEG_INF` / `POS_INF` are ∓∞.
    Range { lo: i128, hi: i128 },
}

impl Interval {
    /// ⊤ — every integer.
    pub const fn top() -> Self {
        Interval::Range {
            lo: NEG_INF,
            hi: POS_INF,
        }
    }

    /// ⊥ — the empty set.
    pub const fn empty() -> Self {
        Interval::Empty
    }

    /// The singleton `[c, c]`.
    pub const fn constant(c: i128) -> Self {
        Interval::Range { lo: c, hi: c }
    }

    /// The range `[lo, hi]`, normalised: `lo > hi` collapses to [`Interval::Empty`].
    pub fn range(lo: i128, hi: i128) -> Self {
        if lo > hi {
            Interval::Empty
        } else {
            Interval::Range { lo, hi }
        }
    }

    /// `[0, hi]` — the classic bound of an `x & mask` (`mask >= 0`) or a
    /// non-negative modulus. `hi < 0` yields ⊥.
    pub fn nonneg_upto(hi: i128) -> Self {
        Interval::range(0, hi)
    }

    /// `true` when this is ⊥.
    pub fn is_empty(self) -> bool {
        matches!(self, Interval::Empty)
    }

    /// `true` when every value is `>= 0` (`lo >= 0`). ⊥ is vacuously true.
    pub fn is_nonneg(self) -> bool {
        match self {
            Interval::Empty => true,
            Interval::Range { lo, .. } => lo >= 0,
        }
    }

    /// `true` when every value is `>= 1` (`lo >= 1`). ⊥ is vacuously true.
    pub fn is_positive(self) -> bool {
        match self {
            Interval::Empty => true,
            Interval::Range { lo, .. } => lo >= 1,
        }
    }

    /// `true` when `0` is provably **not** in the set (`lo > 0` or `hi < 0`),
    /// so a divisor drawn from it can never be zero. ⊥ excludes everything.
    pub fn excludes_zero(self) -> bool {
        match self {
            Interval::Empty => true,
            Interval::Range { lo, hi } => lo > 0 || hi < 0,
        }
    }

    /// `true` when `-1` is provably **not** in the set, so a signed `/`/`%`
    /// by a value drawn from it can never hit the `INT_MIN / -1` overflow.
    pub fn excludes_neg_one(self) -> bool {
        match self {
            Interval::Empty => true,
            Interval::Range { lo, hi } => lo > -1 || hi < -1,
        }
    }

    /// `true` when this set is entirely contained in `[0, len)` — i.e. a
    /// valid index into an array of length `len`. ⊥ is vacuously in bounds.
    pub fn fits_index(self, len: i128) -> bool {
        match self {
            Interval::Empty => true,
            Interval::Range { lo, hi } => lo >= 0 && hi < len,
        }
    }

    /// Lattice order: `self ⊑ other` (subset). ⊥ ⊑ everything.
    pub fn le(self, other: Interval) -> bool {
        match (self, other) {
            (Interval::Empty, _) => true,
            (_, Interval::Empty) => false,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d }) => {
                c <= a && b <= d
            }
        }
    }

    /// Lattice join `self ⊔ other` — the smallest range covering both.
    pub fn join(self, other: Interval) -> Interval {
        match (self, other) {
            (Interval::Empty, x) | (x, Interval::Empty) => x,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d }) => {
                Interval::Range {
                    lo: a.min(c),
                    hi: b.max(d),
                }
            }
        }
    }

    /// Lattice meet `self ⊓ other` — the intersection (⊥ if disjoint).
    pub fn meet(self, other: Interval) -> Interval {
        match (self, other) {
            (Interval::Empty, _) | (_, Interval::Empty) => Interval::Empty,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d }) => {
                Interval::range(a.max(c), b.min(d))
            }
        }
    }

    /// Interval widening `old ▽ new` — the termination guarantee for a loop
    /// fixpoint: an endpoint that moved outward is pushed straight to ∓∞ so the
    /// ascending chain stabilises in one step instead of crawling. `new` must
    /// be `old ⊔ new`'s side (the caller passes the post-join state).
    pub fn widen(self, new: Interval) -> Interval {
        match (self, new) {
            (Interval::Empty, x) => x,
            (x, Interval::Empty) => x,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d }) => {
                Interval::Range {
                    lo: if c < a { NEG_INF } else { a },
                    hi: if d > b { POS_INF } else { b },
                }
            }
        }
    }

    /// Widening with a fixed **threshold ladder** — the precise variant of
    /// [`Interval::widen`]. An endpoint that moves outward snaps to the tightest
    /// threshold still covering `new` instead of jumping straight to ∓∞: the hi
    /// end to the least `t >= new.hi`, the lo end to the greatest `t <= new.lo`,
    /// falling back to ∓∞ when no threshold covers it. This recovers a bound a
    /// modulus / mask re-establishes every iteration (`x = y % C` keeps
    /// `x <= C-1`, so `C-1` as a threshold stops the widening there) while
    /// staying sound (the result still ⊇ `old ⊔ new`) and terminating (the
    /// finite ladder plus ∓∞ is climbed monotonically). `thresholds` need not
    /// be sorted.
    pub fn widen_thresholds(self, new: Interval, thresholds: &[i128]) -> Interval {
        match (self, new) {
            (Interval::Empty, x) | (x, Interval::Empty) => x,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d }) => {
                let lo = if c < a {
                    thresholds
                        .iter()
                        .copied()
                        .filter(|&t| t <= c)
                        .max()
                        .unwrap_or(NEG_INF)
                } else {
                    a
                };
                let hi = if d > b {
                    thresholds
                        .iter()
                        .copied()
                        .filter(|&t| t >= d)
                        .min()
                        .unwrap_or(POS_INF)
                } else {
                    b
                };
                Interval::Range { lo, hi }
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

/// Saturating add that keeps ∓∞ absorbing.
fn sat_add(x: i128, y: i128) -> i128 {
    if x == NEG_INF || y == NEG_INF {
        return NEG_INF;
    }
    if x == POS_INF || y == POS_INF {
        return POS_INF;
    }
    x.saturating_add(y)
}

fn sat_sub(x: i128, y: i128) -> i128 {
    sat_add(x, sat_neg(y))
}

fn sat_neg(x: i128) -> i128 {
    match x {
        NEG_INF => POS_INF,
        POS_INF => NEG_INF,
        v => v.saturating_neg(),
    }
}

/// Saturating multiply with ∓∞ absorbing (sign-aware for the infinities).
fn sat_mul(x: i128, y: i128) -> i128 {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_and_mask_positive_bounds_to_zero_mask() {
        // slot = h & (cap-1), cap-1 = 15 → [0, 15].
        assert_eq!(Interval::top().and_mask(15), Interval::range(0, 15));
    }

    #[test]
    fn test_and_mask_negative_is_top() {
        assert_eq!(Interval::top().and_mask(-1), Interval::top());
    }

    #[test]
    fn test_fits_index_masked_slot_in_bounds() {
        // [0,15] indexes an array of length 16.
        assert!(Interval::range(0, 15).fits_index(16));
        // but not length 15.
        assert!(!Interval::range(0, 15).fits_index(15));
    }

    #[test]
    fn test_rem_const_nonneg_dividend_is_zero_to_c_minus_one() {
        // (seed % 20000) with seed >= 0 → [0, 19999].
        assert_eq!(
            Interval::range(0, POS_INF).rem_const(20000),
            Interval::range(0, 19999)
        );
    }

    #[test]
    fn test_rem_const_unsigned_unknown_dividend_is_symmetric() {
        assert_eq!(Interval::top().rem_const(1000), Interval::range(-999, 999));
    }

    #[test]
    fn test_rem_variable_divisor_nonneg_dividend_stays_nonneg() {
        // seed % size64 with seed in [0, M) and size64 a runtime value ([0,+inf))
        // → [0, M): the fact that unlocks the LCG read loop.
        assert_eq!(
            Interval::range(0, 2147483646).rem_by(Interval::range(0, POS_INF)),
            Interval::range(0, 2147483646)
        );
    }

    #[test]
    fn test_rem_variable_divisor_signed_dividend_is_top() {
        // A possibly-negative dividend by an unknown divisor keeps the guard.
        assert_eq!(Interval::top().rem_by(Interval::top()), Interval::top());
    }

    #[test]
    fn test_rem_constant_divisor_defers_to_rem_const() {
        // A singleton divisor recovers the tighter [0, |c|-1] bound.
        assert_eq!(
            Interval::range(0, POS_INF).rem_by(Interval::constant(20000)),
            Interval::range(0, 19999)
        );
    }

    #[test]
    fn test_excludes_zero_positive_divisor() {
        // d in [3, +inf) (euler7 d>=3) excludes 0 and -1.
        let d = Interval::range(3, POS_INF);
        assert!(d.excludes_zero());
        assert!(d.excludes_neg_one());
        assert!(d.is_positive());
    }

    #[test]
    fn test_excludes_zero_false_when_range_spans_zero() {
        assert!(!Interval::range(-2, 2).excludes_zero());
    }

    #[test]
    fn test_join_meet_le() {
        let a = Interval::range(0, 10);
        let b = Interval::range(5, 20);
        assert_eq!(a.join(b), Interval::range(0, 20));
        assert_eq!(a.meet(b), Interval::range(5, 10));
        assert!(a.le(Interval::range(0, 20)));
        assert!(!a.le(b));
    }

    #[test]
    fn test_meet_disjoint_is_empty() {
        assert_eq!(
            Interval::range(0, 3).meet(Interval::range(5, 9)),
            Interval::Empty
        );
    }

    #[test]
    fn test_widen_pushes_moving_endpoint_to_infinity() {
        // Loop counter climbing: [0,0] then [0,1] widens the hi to +inf.
        let old = Interval::range(0, 0);
        let grown = old.join(Interval::range(1, 1)); // [0,1]
        assert_eq!(old.widen(grown), Interval::range(0, POS_INF));
    }

    #[test]
    fn test_widen_stable_endpoint_kept() {
        // lo stays 0, only hi moves → lo preserved.
        let w = Interval::range(0, 5).widen(Interval::range(0, 9));
        assert_eq!(w, Interval::range(0, POS_INF));
        // nothing moved → unchanged.
        assert_eq!(
            Interval::range(0, 5).widen(Interval::range(0, 5)),
            Interval::range(0, 5)
        );
    }

    #[test]
    fn test_widen_thresholds_snaps_hi_to_modulus_landmark() {
        // [0,12345] grows toward [0, 2147483646]; with 2147483646 (an `% M`
        // landmark) in the ladder the hi snaps there instead of +inf, so the
        // modulo bound survives the fixpoint (the LCG win).
        let old = Interval::range(0, 12345);
        let grown = Interval::range(0, 2147483646);
        let w = old.widen_thresholds(grown, &[19999, 2147483646]);
        assert_eq!(w, Interval::range(0, 2147483646));
    }

    #[test]
    fn test_widen_thresholds_no_covering_threshold_is_infinity() {
        // A hi beyond every threshold still widens to +inf (sound fallback).
        let w = Interval::range(0, 5).widen_thresholds(Interval::range(0, 9), &[7]);
        assert_eq!(w, Interval::range(0, POS_INF));
    }

    #[test]
    fn test_widen_thresholds_empty_ladder_matches_plain_widen() {
        // No thresholds ⇒ identical to the plain ∓∞ widening.
        let old = Interval::range(0, 0);
        let new = Interval::range(0, 1);
        assert_eq!(old.widen_thresholds(new, &[]), old.widen(new),);
    }

    #[test]
    fn test_add_saturates_at_infinity() {
        let x = Interval::range(0, POS_INF);
        let y = Interval::range(1, 1);
        assert_eq!(x.add(y), Interval::range(1, POS_INF));
    }

    #[test]
    fn test_mul_endpoints() {
        // [2,3] * [4,5] = [8,15].
        assert_eq!(
            Interval::range(2, 3).mul(Interval::range(4, 5)),
            Interval::range(8, 15)
        );
        // sign flip: [-2,3] * [4,5] = [-10,15].
        assert_eq!(
            Interval::range(-2, 3).mul(Interval::range(4, 5)),
            Interval::range(-10, 15)
        );
    }

    #[test]
    fn test_shl_const_is_power_of_two_mul() {
        assert_eq!(Interval::range(1, 3).shl_const(2), Interval::range(4, 12));
    }

    #[test]
    fn test_empty_is_bottom_absorbing() {
        assert!(Interval::empty().is_empty());
        assert_eq!(
            Interval::empty().add(Interval::range(1, 2)),
            Interval::Empty
        );
        assert_eq!(
            Interval::empty().join(Interval::range(1, 2)),
            Interval::range(1, 2)
        );
    }

    // ─────────────────────────────────────────────────────────────────
    // Corner cases: endpoint sentinels, ⊤/⊥ fallbacks, overflow branches.
    // Each is a place a wrong result is a silent unsound bound.
    // ─────────────────────────────────────────────────────────────────

    #[test]
    fn test_sub_endpoint_ordering() {
        // [a,b] - [c,d] = [a-d, b-c].
        assert_eq!(
            Interval::range(1, 5).sub(Interval::range(2, 3)),
            Interval::range(-2, 3)
        );
        assert_eq!(
            Interval::range(0, 0).sub(Interval::range(1, 1)),
            Interval::constant(-1)
        );
    }

    #[test]
    fn test_neg_flips_and_reverses_endpoints() {
        assert_eq!(Interval::range(-2, 5).neg(), Interval::range(-5, 2));
        assert_eq!(Interval::constant(3).neg(), Interval::constant(-3));
        assert_eq!(Interval::empty().neg(), Interval::empty());
    }

    #[test]
    fn test_sat_neg_maps_infinities_and_avoids_min_ub() {
        // The two sentinels swap; i128::MIN would overflow a plain negate, so
        // it must saturate, not panic/wrap.
        assert_eq!(sat_neg(NEG_INF), POS_INF);
        assert_eq!(sat_neg(POS_INF), NEG_INF);
        // NEG_INF *is* i128::MIN; sat_neg treats it as −∞ → +∞ (not the wrap).
        assert_eq!(sat_neg(i128::MIN), POS_INF);
        assert_eq!(sat_neg(5), -5);
    }

    #[test]
    fn test_sat_mul_infinity_and_zero_rules() {
        assert_eq!(sat_mul(0, POS_INF), 0, "0·∞ = 0");
        assert_eq!(sat_mul(NEG_INF, 0), 0, "∞·0 = 0");
        assert_eq!(sat_mul(POS_INF, 2), POS_INF);
        assert_eq!(sat_mul(POS_INF, -2), NEG_INF, "+∞ · negative = −∞");
        assert_eq!(sat_mul(NEG_INF, -3), POS_INF, "−∞ · negative = +∞");
        assert_eq!(sat_mul(NEG_INF, POS_INF), NEG_INF, "signs differ → −∞");
        assert_eq!(sat_mul(3, 4), 12);
    }

    #[test]
    fn test_add_indeterminate_infinity_is_saturated_not_wrapped() {
        // −∞ + +∞ is genuinely indeterminate; `sat_add` checks −∞ first, so it
        // resolves to −∞ (a sound over-approx: the whole line contains it).
        assert_eq!(sat_add(NEG_INF, POS_INF), NEG_INF);
        assert_eq!(sat_add(POS_INF, NEG_INF), NEG_INF);
    }

    #[test]
    fn test_shl_const_overflow_branch() {
        // shift ≥ 127 exceeds i128 precision: only 0 stays 0, ⊥ stays ⊥,
        // everything else is conservatively ⊤.
        assert_eq!(Interval::constant(0).shl_const(200), Interval::constant(0));
        assert_eq!(Interval::empty().shl_const(200), Interval::empty());
        assert_eq!(Interval::range(1, 2).shl_const(200), Interval::top());
        // A normal shift is a multiply by 2^shift.
        assert_eq!(Interval::range(1, 3).shl_const(2), Interval::range(4, 12));
    }

    #[test]
    fn test_rem_const_zero_divisor_is_top() {
        assert_eq!(Interval::range(0, 10).rem_const(0), Interval::top());
    }

    #[test]
    fn test_nonneg_upto_negative_is_empty() {
        assert_eq!(Interval::nonneg_upto(-1), Interval::empty());
        assert_eq!(Interval::nonneg_upto(3), Interval::range(0, 3));
    }

    // ─────────────────────────────────────────────────────────────────
    // Deterministic grid property tests. The domain is enumerated
    // exhaustively over a small endpoint ladder (incl. ∓∞); soundness is
    // checked against every concrete member in a window. A bug in any
    // transfer or in the lattice order surfaces as a failing
    // (interval, concrete) pair rather than a hand-picked example passing.
    // ─────────────────────────────────────────────────────────────────

    /// Endpoint ladder: small finite values plus the two sentinels.
    const LADDER: [i128; 9] = [NEG_INF, -3, -2, -1, 0, 1, 2, 3, POS_INF];

    /// Every representable interval over [`LADDER`] — `Empty` plus each
    /// `lo <= hi` pair.
    fn all_intervals() -> Vec<Interval> {
        let mut v = vec![Interval::Empty];
        for &lo in &LADDER {
            for &hi in &LADDER {
                if lo <= hi {
                    v.push(Interval::Range { lo, hi });
                }
            }
        }
        v
    }

    /// The concrete integers in `iv`, clamped to a window so an unbounded
    /// endpoint still yields test points near the boundary. Sufficient to
    /// catch unsoundness: a too-narrow *finite* result is produced only by
    /// *finite* inputs, which the window enumerates fully.
    fn concrete_members(iv: Interval) -> Vec<i128> {
        match iv {
            Interval::Empty => vec![],
            Interval::Range { lo, hi } => {
                let lo_c = lo.max(-8);
                let hi_c = hi.min(8);
                (lo_c..=hi_c).collect()
            }
        }
    }

    /// `z ∈ iv`.
    fn contains(iv: Interval, z: i128) -> bool {
        match iv {
            Interval::Empty => false,
            Interval::Range { lo, hi } => lo <= z && z <= hi,
        }
    }

    /// Soundness of a binary transfer: every concrete result lands in the
    /// abstract result. `conc` returns `None` where the concrete op is
    /// undefined (e.g. `% 0`).
    fn assert_sound_binary(
        name: &str,
        abs: impl Fn(Interval, Interval) -> Interval,
        conc: impl Fn(i128, i128) -> Option<i128>,
    ) {
        for a in all_intervals() {
            for b in all_intervals() {
                let r = abs(a, b);
                for x in concrete_members(a) {
                    for y in concrete_members(b) {
                        if let Some(z) = conc(x, y) {
                            assert!(
                                contains(r, z),
                                "{name}: {a:?} ⊙ {b:?} = {r:?} must contain {x}⊙{y}={z}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// Monotonicity of a binary transfer in both arguments: `a ⊑ a' ⇒
    /// f(a,b) ⊑ f(a',b)` and symmetrically.
    fn assert_monotone_binary(name: &str, f: impl Fn(Interval, Interval) -> Interval) {
        let ivs = all_intervals();
        for &a in &ivs {
            for &a2 in &ivs {
                if !a.le(a2) {
                    continue;
                }
                for &b in &ivs {
                    assert!(
                        f(a, b).le(f(a2, b)),
                        "{name} not monotone in arg1: {a:?}⊑{a2:?} but f(a,b)={:?} ⋢ f(a',b)={:?}",
                        f(a, b),
                        f(a2, b)
                    );
                    assert!(f(b, a).le(f(b, a2)), "{name} not monotone in arg2");
                }
            }
        }
    }

    #[test]
    fn prop_add_sub_mul_are_sound() {
        assert_sound_binary("add", |a, b| a.add(b), |x, y| Some(x + y));
        assert_sound_binary("sub", |a, b| a.sub(b), |x, y| Some(x - y));
        assert_sound_binary("mul", |a, b| a.mul(b), |x, y| Some(x * y));
    }

    #[test]
    fn prop_neg_is_sound() {
        for a in all_intervals() {
            let r = a.neg();
            for x in concrete_members(a) {
                assert!(contains(r, -x), "neg {a:?}={r:?} must contain -{x}");
            }
        }
    }

    #[test]
    fn prop_rem_and_shl_are_sound() {
        // rem_const over each finite constant in the ladder.
        for &c in &[-3i128, -2, -1, 1, 2, 3] {
            assert_sound_binary(
                "rem_const",
                move |a, _| a.rem_const(c),
                move |x, _| Some(x % c),
            );
        }
        assert_sound_binary(
            "rem_by",
            |a, b| a.rem_by(b),
            |x, y| if y == 0 { None } else { Some(x % y) },
        );
        // and_mask over each finite non-negative mask.
        for &m in &[0i128, 1, 2, 3] {
            assert_sound_binary(
                "and_mask",
                move |a, _| a.and_mask(m),
                move |x, _| Some(x & m),
            );
        }
        for shift in 0u32..4 {
            for a in all_intervals() {
                let r = a.shl_const(shift);
                for x in concrete_members(a) {
                    assert!(
                        contains(r, x << shift),
                        "shl {a:?}<<{shift} must contain {}",
                        x << shift
                    );
                }
            }
        }
    }

    #[test]
    fn prop_lattice_ops_are_sound_and_monotone() {
        // join over-approximates both operands; meet under-approximates.
        for a in all_intervals() {
            for b in all_intervals() {
                let j = a.join(b);
                assert!(a.le(j) && b.le(j), "join {a:?}⊔{b:?}={j:?} must be ≥ both");
                let m = a.meet(b);
                assert!(m.le(a) && m.le(b), "meet {a:?}⊓{b:?}={m:?} must be ≤ both");
            }
        }
        assert_monotone_binary("join", |a, b| a.join(b));
        assert_monotone_binary("meet", |a, b| a.meet(b));
        assert_monotone_binary("add", |a, b| a.add(b));
        assert_monotone_binary("mul", |a, b| a.mul(b));
    }

    #[test]
    fn prop_widen_is_upper_bound_and_terminates() {
        // widen(a, b) ⊒ a ⊔ b for every pair (sound over-approximation).
        for a in all_intervals() {
            for b in all_intervals() {
                assert!(
                    a.join(b).le(a.widen(b)),
                    "widen {a:?}▽{b:?}={:?} must be ≥ join {:?}",
                    a.widen(b),
                    a.join(b)
                );
            }
        }
        // Ascending chain: from any start, feeding an ever-growing range must
        // stabilise (endpoints jump to ∓∞) in a bounded number of steps — the
        // termination guarantee a loop fixpoint rides.
        for &start in &all_intervals() {
            let mut acc = start;
            let mut steps = 0;
            loop {
                let next = acc.widen(acc.join(Interval::range(-(steps as i128), steps as i128)));
                if next == acc {
                    break;
                }
                acc = next;
                steps += 1;
                assert!(
                    steps <= 4,
                    "widen chain from {start:?} did not stabilise in ≤4 steps"
                );
            }
        }
    }
}
