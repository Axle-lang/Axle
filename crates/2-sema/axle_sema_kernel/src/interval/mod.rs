//! Integer interval lattice — the abstract domain a range analysis rides.
//!
//! Pure, language-agnostic mechanism (L0, R-09): a bounded integer interval
//! `[lo, hi]` with ±∞ endpoints, its lattice operations (join / meet / the
//! **widening** that guarantees a loop fixpoint terminates and the
//! **narrowing** that recovers precision on the way down), the branch-narrowing
//! refinements a comparison edge applies (`< <= > >= == !=`), and the
//! integer-arithmetic transfer functions (`+ − × / & | ^ % << >>`, negation).
//!
//! `axle_sema` maps HIR expressions onto these and drives them to a fixpoint
//! with [`crate::dataflow`]; the kernel owns the algebra and the convergence,
//! never an Axle type.
//!
//! Endpoints are `i128`, wide enough to hold every machine-integer window this
//! compiler has — `u64::MAX` does not fit in an `i64`, and `i64::MIN` does not
//! fit in a `u64`, so nothing narrower would hold both. [`i128::MIN`] /
//! [`i128::MAX`] serve as the `∓∞` sentinels no real value collides with.
//!
//! All arithmetic **saturates** to those sentinels rather than wrapping — an
//! abstract bound that overflows i128 is simply "unbounded on that side", which
//! is sound (a superset of the concrete set).
//!
//! The one place the domain meets a *type* is [`Interval::of_kind`] and
//! [`Interval::fit_in`], which take an [`IntKind`] — width and signedness, no
//! Axle type — so the discipline "a bound that could wrap is not a bound" is
//! stated once here rather than re-derived by each caller.

use axle_common::IntKind;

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
    /// `[lo, hi]`, invariant `lo <= hi`; [`NEG_INF`] / [`POS_INF`] are ∓∞.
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

    /// Every value a `kind` can hold — the window a result of that type wraps
    /// into.
    pub const fn of_kind(kind: IntKind) -> Self {
        Interval::Range {
            lo: kind.min(),
            hi: kind.max(),
        }
    }

    /// `self` if it wholly fits `kind`'s window, ⊤ otherwise.
    ///
    /// The discipline `+ − × <<` and every narrowing conversion share: an
    /// interval is an exact bound only when no wrap is possible. A computed
    /// bound that leaves the window says nothing about the value the hardware
    /// produces — the wrapped result can land anywhere in the window — so the
    /// honest answer is ⊤ rather than the unwrapped arithmetic.
    ///
    /// **Not** `wrap`ping the endpoints: wrapping `[0, 300]` into `u8` would
    /// give `[0, 44]`, which excludes the perfectly reachable `100`. Only a
    /// singleton could be wrapped soundly, and the caller that wants that
    /// asks [`IntKind::wrap`] directly.
    ///
    /// Answers ⊤, not the window, and keeps ⊥ as ⊥, unlike [`Interval::stored_in`]:
    /// this is a computed *result* whose caller may know no window at all, so it
    /// claims nothing; a stored cell is always read back through its type, which
    /// makes the window the sound and tighter reading.
    pub fn fit_in(self, kind: IntKind) -> Self {
        if self.le(Interval::of_kind(kind)) {
            self
        } else {
            Interval::top()
        }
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
    #[must_use]
    pub fn is_nonneg(self) -> bool {
        match self {
            Interval::Empty => true,
            Interval::Range { lo, .. } => lo >= 0,
        }
    }

    /// [`Self::is_nonneg`], **inhabited**: the reading a caller may keep a
    /// lower bound on, as opposed to the lattice's vacuous one.
    ///
    /// The two differ on ⊥ alone, which is both the empty set and the state an
    /// analysis reaches by accident — so a rule that raises a lower bound,
    /// drops a check, or keeps a value alive off the strength of
    /// non-negativity asks this, while a rule merely testing emptiness asks
    /// [`Self::is_empty`]. Raising a bound on the vacuous reading produces an
    /// interval *above* the input, i.e. a widening that shrinks.
    #[must_use]
    pub fn proves_nonneg(self) -> bool {
        !self.is_empty() && self.is_nonneg()
    }

    /// `true` when every value is `>= 1` (`lo >= 1`). ⊥ is vacuously true.
    #[must_use]
    pub fn is_positive(self) -> bool {
        match self {
            Interval::Empty => true,
            Interval::Range { lo, .. } => lo >= 1,
        }
    }

    /// `true` when `0` is provably **not** in the set (`lo > 0` or `hi < 0`),
    /// so a divisor drawn from it can never be zero. ⊥ excludes everything.
    #[must_use]
    pub fn excludes_zero(self) -> bool {
        match self {
            Interval::Empty => true,
            Interval::Range { lo, hi } => lo > 0 || hi < 0,
        }
    }

    /// `true` when `-1` is provably **not** in the set, so a signed `/`/`%`
    /// by a value drawn from it can never hit the `INT_MIN / -1` overflow.
    #[must_use]
    pub fn excludes_neg_one(self) -> bool {
        match self {
            Interval::Empty => true,
            Interval::Range { lo, hi } => lo > -1 || hi < -1,
        }
    }

    /// `true` when this set is entirely contained in `[0, len)` — i.e. a
    /// valid index into an array of length `len`. ⊥ is vacuously in bounds.
    #[must_use]
    pub fn fits_index(self, len: i128) -> bool {
        match self {
            Interval::Empty => true,
            Interval::Range { lo, hi } => lo >= 0 && hi < len,
        }
    }

    /// Lattice order: `self ⊑ other` (subset). ⊥ ⊑ everything.
    #[must_use]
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
    /// ascending chain stabilises in one step instead of crawling. `new` is the
    /// post-join state: it must contain `old`.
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
}

/// Saturating add that keeps ∓∞ absorbing.
pub(crate) fn sat_add(x: i128, y: i128) -> i128 {
    if x == NEG_INF || y == NEG_INF {
        return NEG_INF;
    }
    if x == POS_INF || y == POS_INF {
        return POS_INF;
    }
    x.saturating_add(y)
}

/// Saturating subtraction that keeps ∓∞ absorbing.
pub(crate) fn sat_sub(x: i128, y: i128) -> i128 {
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

/// The largest remainder magnitude a divisor in `[lo, hi]` allows: one below
/// its largest magnitude, unbounded when that is, and unbounded for a divisor of
/// exactly zero (which has no remainder to bound).
fn max_remainder(lo: i128, hi: i128) -> i128 {
    match mag_bound(lo, hi) {
        0 | POS_INF => POS_INF,
        magnitude => magnitude - 1,
    }
}

/// The largest magnitude `|x|` any `x ∈ [lo, hi]` can take, saturating an
/// infinite endpoint to `+∞`. Sentinel-aware: [`NEG_INF`] *is* `i128::MIN`,
/// whose bare `.abs()` overflows, so the sentinels short-circuit before any
/// negate.
fn mag_bound(lo: i128, hi: i128) -> i128 {
    abs_sat(lo).max(abs_sat(hi))
}

/// `|x|`, mapping either infinity to `+∞` and saturating so `i128::MIN` cannot
/// overflow a plain negate.
fn abs_sat(x: i128) -> i128 {
    match x {
        NEG_INF | POS_INF => POS_INF,
        v => v.saturating_abs(),
    }
}

/// The magnitude bits of an `i128` (all but the sign bit): a shift by this many
/// or more has left the type's precision, and `1 << I128_VALUE_BITS` is the sign
/// bit itself.
const I128_VALUE_BITS: u32 = 127;

/// Whether `count` is a shift count inside the `i128` value width.
fn is_shift_count(count: i128) -> bool {
    (0..i128::from(I128_VALUE_BITS)).contains(&count)
}

/// Arithmetic right shift of an endpoint, saturating the shift amount to the
/// i128 width and keeping ∓∞ absorbing. Floors toward −∞ (signed `>>`).
fn sat_shr(x: i128, s: u32) -> i128 {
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
fn all_ones_cover(v: i128) -> i128 {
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

mod bitwise;
mod cell;
mod convert;
mod transfers;
mod trip;

pub use convert::{IntConversion, OutOfRange};
pub use trip::{trip_ceiling, RangeInclusion};

#[cfg(test)]
mod soundness_tests;

#[cfg(test)]
mod tests;
