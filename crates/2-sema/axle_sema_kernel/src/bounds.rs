//! Bound obligations — the one question every bounds tier asks, asked once.
//!
//! An indexed access poses one question: **is `0 ≤ index < bound`?** Several
//! analyses answer it in their own vocabulary (a constant against an
//! [`crate::interval`], a difference from [`crate::relational`], a separate
//! non-negativity boolean), so an access whose lower half one store knows and whose
//! upper half another knows is proven by neither. This module states the
//! obligation once and discharges it from **both** stores at once.
//!
//! Language-agnostic (L0, R-09): keys are opaque `u32`s in the caller's numbering,
//! shared by both stores. [`SENTINEL_KEY`](crate::relational::SENTINEL_KEY) is the
//! constant zero (κ0).
//!
//! **Both stores, one key space.** Each half is decided by `diff_ub`, the
//! tightest provable bound on `hi − lo`, the **minimum** of the two stores:
//!
//! ```text
//!   hi − lo  ≤  min( query_diff(hi, lo) ,  interval_hi(hi) − interval_lo(lo) )
//! ```
//!
//! A term bounded above by one store and below by the other is bounded here. κ0
//! has the interval `[0, 0]`, so the per-term bounds are the degenerate directions
//! of the same primitive (`diff_ub(k, κ0)` is `k`'s upper bound, `diff_ub(κ0, k)`
//! the negated lower bound), and a plain non-negativity proof is seeded as
//! `[0, +∞)` and composes with everything.
//!
//! **Sound, not complete.** [`discharge`] returning `false` means *unproven*: keep
//! the check. [`POS_INF`] dominates a sum, so a tight addend never cancels an
//! unknown one.
//!
//! **Abstract bounds, concrete arithmetic.** Everything here is exact `i128`
//! reasoning about the *mathematical* index; the caller elides a check on the
//! *machine* value. They coincide only where the index type holds the result, and
//! the **conjunction** of both halves confines it to a representable range, so
//! [`Verdict::proven`] licenses an elision and a single half never does (argument
//! on `lower_holds`).
//!
//! **⊥ proves nothing, in either store.** An empty [`Interval`] sits at the
//! contradictory end of the lattice and read literally would discharge every
//! obligation on the key. That elision helps only dead code, while a ⊥ reached by
//! accident ([`Interval::range`] normalises a crossed `lo > hi` to one) would
//! silently unguard every access on the term. The difference store has the same ⊥
//! ([`crate::relational::MaxBound`] bottoms at [`NEG_INF`]; a negative cycle is
//! the same contradiction), refused on the same terms. See [`Stores::intervals`]
//! and [`Stores::diffs`].
//!
//! **Deposited, not re-proven.** [`FactStore`] fills the interval half: sources
//! deposit what each proved, the store **intersects**, and [`is_nonneg`] /
//! [`lower_of`] / [`upper_of`] answer off the result, so non-negativity is a
//! lookup (the same `diff_ub` against κ0) rather than an analysis every consumer
//! rewrites.

use crate::interval::{Interval, NEG_INF, POS_INF};
use crate::relational::{query_diff_bound, Dbc, DiffBound, SENTINEL_KEY};

mod facts;
mod intervals;
mod window;

pub use facts::{is_nonneg, lower_of, nonneg_proof, upper_of, FactStore, TermFact};
pub use intervals::Intervals;
pub use window::{window_standing, WindowStanding};

/// The upper limit an index must clear.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bound {
    /// A compile-time constant length — a static `T[N]`.
    Const(i128),
    /// A tracked term: a length known only by its relations to other terms.
    Key(u32),
}

/// The index side of an obligation: `base + shift + off`, where `shift` is a
/// second tracked term (a variable offset, absent for a plain `arr[i]`) and
/// `off` a constant displacement (the `+ 1` of `arr[i + 1]`).
///
/// Two terms because that is what an access spells and the difference domain
/// cannot *store* (`base + shift ≤ c` is a three-variable fact); it can be
/// **answered** by splitting the sum through κ0 — see `sum_ub`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Index {
    /// The index's principal term.
    pub base: u32,
    /// A second term added to it, when the index carries a variable shift.
    pub shift: Option<u32>,
    /// The constant displacement added to the terms.
    pub off: i128,
}

impl Index {
    /// The plain `arr[base]`.
    pub fn plain(base: u32) -> Self {
        Index {
            base,
            shift: None,
            off: 0,
        }
    }

    /// `arr[base + off]` with a constant displacement.
    pub fn offset(base: u32, off: i128) -> Self {
        Index {
            base,
            shift: None,
            off,
        }
    }
}

/// One access's proof obligation: `0 ≤ index < bound`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Obligation {
    /// The index expression, decomposed into tracked terms plus a constant.
    pub index: Index,
    /// The exclusive upper limit.
    pub bound: Bound,
}

/// The two stores an obligation is discharged from, sharing one key space.
#[derive(Clone, Copy)]
pub struct Stores<'a> {
    /// Per-term `[lo, hi]` facts. An **absent key** is ⊤ (*nothing proven*), so an
    /// empty store is legal and the difference store alone decides.
    ///
    /// An [`Interval::Empty`] entry proves **nothing**, like an absent one. As a
    /// lattice value ⊥ is *unreachable* and a bound on it holds vacuously, so ⊥
    /// would discharge every obligation on the key; this store refuses that. A
    /// vacuous discharge helps only dead code, but ⊥ can be *arrived at*:
    /// [`Interval::range`] normalises a crossed `lo > hi`, so an uncross-checked
    /// floor and ceiling produce one by accident and would silently unguard every
    /// access on the term. Only a *caller's own* reachability analysis may skip an
    /// obligation it knows is dead.
    ///
    /// Omitting a key, [`Interval::top`] and ⊥ therefore mean the same safe thing.
    pub intervals: &'a Intervals,
    /// Difference constraints `hi − lo ≤ c` among the same keys.
    ///
    /// A **contradictory** store proves nothing either: an unsatisfiable set
    /// entails every bound, so a ⊥ edge or a negative cycle would discharge every
    /// obligation on the key. [`crate::relational::query_diff_bound`] reports that
    /// case instead of the arbitrarily tight number it implies.
    pub diffs: &'a Dbc,
}

/// Which halves of an obligation the stores proved.
///
/// Both are reported because the failures call for opposite fixes (a missing
/// length relation versus a missing floor), which the conjunction hides.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Verdict {
    /// `index < bound` is proven.
    pub upper: bool,
    /// `index ≥ 0` is proven — of the **mathematical** index.
    ///
    /// A report, not a licence: two separately floored terms can wrap in a
    /// fixed-width addition, and only [`Verdict::proven`] adds the ceiling that
    /// keeps it representable (co-proof on `lower_holds`). An elision keys on
    /// `proven`; this field says *which* fact is missing.
    pub lower: bool,
}

impl Verdict {
    /// The obligation as a whole — both halves, since an index proven below the
    /// length but not proven non-negative is not a safe access.
    pub fn proven(self) -> bool {
        self.upper && self.lower
    }
}

/// `true` when `0 ≤ index < bound` is **proven** by the two stores together.
///
/// `false` is "not proven", never "violated". Both halves must hold and often come
/// from different stores. `max_hops` caps the difference domain's transitive
/// composition; raising it only proves more, trading compile time for reach.
#[must_use = "the verdict decides whether a check may be elided"]
pub fn discharge(o: &Obligation, s: Stores<'_>, max_hops: u32) -> bool {
    verdict(o, s, max_hops).proven()
}

/// [`discharge`], keeping the two halves apart — for a caller that reports
/// *why* an access kept its check.
#[must_use = "the two halves are the only record of which fact is missing"]
pub fn verdict(o: &Obligation, s: Stores<'_>, max_hops: u32) -> Verdict {
    Verdict {
        upper: upper_holds(o, s, max_hops),
        lower: lower_holds(o, s, max_hops),
    }
}

/// The upper half: `index < bound`.
///
/// Both [`Bound`] forms are one query against a different subtrahend: against a
/// term `len`, `index − len ≤ −1 − off`; against a constant `n`,
/// `index − κ0 ≤ n − 1 − off`, since `x − κ0` **is** `x`. An interval on the
/// index alone therefore discharges a constant length.
fn upper_holds(o: &Obligation, s: Stores<'_>, max_hops: u32) -> bool {
    let (lo_key, limit) = match o.bound {
        Bound::Key(len) => (len, sub(-1, o.index.off)),
        Bound::Const(n) => (SENTINEL_KEY, sub(sub(n, 1), o.index.off)),
    };
    let ub = index_ub(s, &o.index, lo_key, max_hops);
    // `POS_INF` is "nothing proven"; a limit saturated to the same value must
    // not read as a bound it clears.
    ub != POS_INF && ub <= limit
}

/// The lower half: `index ≥ 0`, i.e. `κ0 − (base + shift) ≤ off`.
///
/// A separate non-negativity proof belongs in [`Stores::intervals`] as `[0, +∞)`,
/// where it composes with a constant displacement and the difference store.
///
/// **Why summing two floors is legitimate here.** With a `shift` this concludes
/// `base + shift ≥ −off` from a bound on each addend, the inference
/// `a ≥ 0 ∧ b ≥ 0 ⟹ a + b ≥ 0` that a per-value analysis rightly refuses: two
/// large non-negative addends wrap to a **negative** sum with no trap.
///
/// The upper co-bound is always present, since an elision requires
/// [`Verdict::proven`]. Together the halves confine the mathematical
/// `base + shift` to `[−off, bound − 1 − off]`, representable whenever `bound`
/// and `off` are, so the machine addition computes the mathematical sum (a wrap
/// would contradict a proven bound). The kernel cannot see the index type, so
/// that premise is the caller's to keep; it is free for a [`Bound::Key`] naming a
/// real length and a displacement read off the source.
fn lower_holds(o: &Obligation, s: Stores<'_>, max_hops: u32) -> bool {
    let base = diff_ub(s, SENTINEL_KEY, o.index.base, max_hops);
    let total = match o.index.shift {
        None => base,
        // κ0 − (a + b) = (κ0 − a) + (κ0 − b), exactly — no split to choose.
        Some(sh) => add(base, diff_ub(s, SENTINEL_KEY, sh, max_hops)),
    };
    total <= o.index.off
}

/// The tightest provable bound on `(base + shift) − lo`, without the constant
/// displacement (folded into the compared limit).
fn index_ub(s: Stores<'_>, index: &Index, lo: u32, max_hops: u32) -> i128 {
    match index.shift {
        None => diff_ub(s, index.base, lo, max_hops),
        Some(sh) => sum_ub(s, [index.base, sh], lo, max_hops),
    }
}

/// The tightest provable bound on `(a + b) − lo`: a **three-term** question in a
/// domain that stores only two-term relations. κ0 is zero, so the sum splits two
/// ways into ordinary differences:
///
/// ```text
///   (a + b) − lo  =  (a − κ0) + (b − lo)  =  (b − κ0) + (a − lo)
/// ```
///
/// Either bounds it, so the answer is the **min**: whichever addend the state
/// relates to `lo` does the work, the other is bounded against zero (the
/// cancellation `buf[i + k]` against `buf.length ≥ k + C` needs).
///
/// **Wrap-safe only as the upper half of a discharge**; the mirrored split in
/// `lower_holds` is wrap-safe because this one runs beside it. Neither licenses
/// eliding a machine check alone (co-proof on `lower_holds`).
fn sum_ub(s: Stores<'_>, addends: [u32; 2], lo: u32, max_hops: u32) -> i128 {
    let [a, b] = addends;
    let split = |x: u32, y: u32| {
        add(
            diff_ub(s, x, SENTINEL_KEY, max_hops),
            diff_ub(s, y, lo, max_hops),
        )
    };
    split(a, b).min(split(b, a))
}

/// The tightest provable bound on `hi − lo`, composing **both** stores.
///
/// The relational store answers directly; the interval store as
/// `hi − lo ≤ interval_hi(hi) − interval_lo(lo)`. Both are sound, so the answer is
/// their minimum, and either may be the only finite one.
///
/// [`POS_INF`] is "nothing proven", and **both** stores' ⊥ report exactly that, not
/// the [`NEG_INF`] its lattice position suggests: an empty interval on either
/// endpoint, or a difference store found unsatisfiable. The refusal is symmetric
/// because a vacuous discharge costs the same silently unguarded write whichever
/// store gave it. A ⊥ on one side costs nothing the other carried. See
/// [`Stores::intervals`] and [`Stores::diffs`].
fn diff_ub(s: Stores<'_>, hi: u32, lo: u32, max_hops: u32) -> i128 {
    if hi == lo {
        return 0;
    }
    let relational = match query_diff_bound(s.diffs, hi, lo, max_hops) {
        DiffBound::Proven(c) => c,
        DiffBound::Unproven | DiffBound::Infeasible => POS_INF,
    };
    let from_intervals = match (bound_of(s, hi), bound_of(s, lo)) {
        (Interval::Empty, _) | (_, Interval::Empty) => POS_INF,
        (Interval::Range { lo: _, hi: h }, Interval::Range { lo: l, hi: _ }) => {
            if h == POS_INF || l == NEG_INF {
                POS_INF
            } else {
                h.saturating_sub(l)
            }
        }
    };
    relational.min(from_intervals)
}

/// A key's interval: κ0 is the constant zero by construction, an untracked key
/// is ⊤.
fn bound_of(s: Stores<'_>, key: u32) -> Interval {
    if key == SENTINEL_KEY {
        return Interval::constant(0);
    }
    s.intervals.get(key).copied().unwrap_or_else(Interval::top)
}

/// Add two bounds with **unproven dominating** ([`POS_INF`] on either side wins);
/// saturating, so an `i128` overflow becomes "unbounded", not a tighter lie.
fn add(a: i128, b: i128) -> i128 {
    if a == POS_INF || b == POS_INF {
        POS_INF
    } else {
        a.saturating_add(b)
    }
}

/// `a − b` for the *limit* side of a comparison, saturating; a limit overflowing
/// to [`NEG_INF`] is one no bound clears, the conservative direction.
fn sub(a: i128, b: i128) -> i128 {
    a.saturating_sub(b)
}

#[cfg(test)]
mod tests;
