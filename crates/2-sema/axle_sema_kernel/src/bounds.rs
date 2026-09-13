//! Bound obligations — the one question every bounds tier asks, asked once.
//!
//! An indexed access poses exactly one question: **is `0 ≤ index < bound`?**
//! Five analyses answer it today and each states it in its own vocabulary — a
//! constant compared against an [`crate::interval`], a difference queried from
//! [`crate::relational`], a non-negativity carried as a separate boolean — so an
//! access whose *lower* half is known to one and whose *upper* half is known to
//! another is proven by neither. This module states the obligation once and
//! discharges it from **both** stores at the same time.
//!
//! Pure, language-agnostic mechanism (L0, R-09): keys are opaque `u32`s in the
//! caller's own numbering, shared by the two stores. Key
//! [`SENTINEL_KEY`](crate::relational::SENTINEL_KEY) is the constant zero (κ0),
//! the convention the difference domain already builds on.
//!
//! **Both stores, one key space.** The composition is the point. Each half of
//! the obligation is decided by `diff_ub`, the tightest provable bound on
//! `hi − lo`, which is the **minimum** of what the two stores say:
//!
//! ```text
//!   hi − lo  ≤  min( query_diff(hi, lo) ,  interval_hi(hi) − interval_lo(lo) )
//! ```
//!
//! Either store alone may leave a term unbounded; a term bounded above by one
//! and below by the other is bounded here. Because κ0 has the interval `[0, 0]`,
//! the degenerate directions of the same primitive are the per-term bounds —
//! `diff_ub(k, κ0)` is the upper bound of `k`, `diff_ub(κ0, k)` the negated
//! lower bound — so a caller with a plain non-negativity proof seeds it as the
//! interval `[0, +∞)` and it composes with everything else rather than being
//! consulted as a special case.
//!
//! **Sound, not complete.** Every answer is an upper bound that holds whenever
//! the stores' facts hold; [`discharge`] returning `false` means *unproven*, and
//! a caller must read it as *keep the check*. Unproven ([`POS_INF`]) always
//! dominates a sum, so a tight bound on one addend can never cancel an unknown
//! bound on another.
//!
//! **Abstract bounds, concrete arithmetic.** Everything here is exact `i128`
//! reasoning about the *mathematical* value of an index; the caller elides a
//! check on the *machine* value. The two coincide only where the caller's index
//! type holds the mathematical result, and it is the **conjunction** of the two
//! halves that confines it to a representable range. So [`Verdict::proven`] is
//! what licenses an elision and a single half never is — the argument is written
//! out on `lower_holds`, whose two-addend sum is otherwise exactly the inference
//! a per-value non-negativity analysis must refuse.
//!
//! **⊥ proves nothing here — in either store.** An empty [`Interval`] on a key
//! sits at the contradictory end of the lattice, so read literally it would
//! discharge every obligation naming that key. This module refuses that reading:
//! the elision it would buy applies only to code that never runs, while a ⊥
//! reached by accident — [`Interval::range`] normalises a crossed `lo > hi` to
//! one — would silently unguard every access on the term. The difference store
//! has the same ⊥ ([`crate::relational::MaxBound`] bottoms at [`NEG_INF`], and a
//! negative cycle is the same contradiction spelled as a walk), so it is refused
//! on the same terms rather than trusted for being a number. See
//! [`Stores::intervals`] and [`Stores::diffs`].
//!
//! **Deposited, not re-proven.** [`FactStore`] fills the interval half: several
//! sources deposit what each proved about a term, the store **intersects**, and
//! [`is_nonneg`] / [`lower_of`] / [`upper_of`] answer off the result. That is
//! what keeps non-negativity a *lookup* — the same `diff_ub` against κ0 the
//! obligation's lower half already runs on — instead of an analysis every
//! consumer writes again, slightly differently, and stamps somewhere else.

use std::collections::BTreeMap;

use crate::interval::{Interval, NEG_INF, POS_INF};
use crate::relational::{query_diff_bound, Dbc, DiffBound, SENTINEL_KEY};

mod facts;

pub use facts::{is_nonneg, lower_of, nonneg_proof, upper_of, FactStore, TermFact};

/// The per-term interval store: a key's proven `[lo, hi]`. An absent key is ⊤
/// (nothing proven). Keyed in the same `u32` space as the [`Dbc`].
pub type Intervals = BTreeMap<u32, Interval>;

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
/// Two terms rather than one because that is what an access actually spells and
/// what the difference domain cannot *store*: `base + shift ≤ c` is a
/// three-variable fact. It can still be **answered**, by splitting the sum
/// through κ0 — see `sum_ub`.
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
    /// Per-term `[lo, hi]` facts. An **absent key** is ⊤, *nothing proven*, so a
    /// store with no entries at all is legal: the difference store alone then
    /// decides.
    ///
    /// An [`Interval::Empty`] entry proves **nothing here**, the same as an
    /// absent one. Read as a lattice value ⊥ means *contradictory*, hence
    /// *unreachable*, and a bound mentioning an unreachable term holds
    /// vacuously — so the tempting reading is that ⊥ discharges every obligation
    /// naming the key. This store deliberately refuses that reading.
    ///
    /// The reason is asymmetric cost. A vacuous discharge buys an elision only
    /// in code that never runs, which is worth nothing; but ⊥ can be *arrived
    /// at* rather than asserted — [`Interval::range`] normalises a crossed
    /// `lo > hi` to it, so a floor and a ceiling computed independently and
    /// never cross-checked produce one by accident. A single such entry on a
    /// plain index's `base` would prove that access and every other access on
    /// the same term, silently, with no other fact in either store. Trading an
    /// optimisation worth nothing against a silent unguarded write is not a
    /// trade, so ⊥ collapses to "unproven" and only a *caller's own*
    /// reachability analysis may skip an obligation it knows is dead.
    ///
    /// A caller with no fact about a key therefore has three spellings that all
    /// mean the same safe thing — omit it, [`Interval::top`], or ⊥ — and none of
    /// them can elide a check.
    pub intervals: &'a Intervals,
    /// Difference constraints `hi − lo ≤ c` among the same keys.
    ///
    /// A **contradictory** store proves nothing here either, for the reason its
    /// interval counterpart does not: an unsatisfiable constraint set entails
    /// every bound, so a single ⊥ edge — or a negative cycle, the same
    /// contradiction spelled as a walk — would discharge every obligation
    /// naming the key with no other fact behind it. The query used here is
    /// [`crate::relational::query_diff_bound`], which reports that case instead
    /// of returning the arbitrarily tight number it implies.
    pub diffs: &'a Dbc,
}

/// Which halves of an obligation the stores proved.
///
/// Both are reported because the two failures call for opposite fixes — a
/// missing length relation versus a missing floor on the index — and a caller
/// that only sees the conjunction cannot tell an obligation it *nearly* proved
/// from one it never had a fact about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Verdict {
    /// `index < bound` is proven.
    pub upper: bool,
    /// `index ≥ 0` is proven — of the **mathematical** index.
    ///
    /// A report, not a licence. On its own it says nothing about the machine
    /// value, because the sum of two separately-floored terms is what a
    /// fixed-width addition can wrap; only [`Verdict::proven`] adds the ceiling
    /// that keeps the arithmetic representable (co-proof on `lower_holds`). An
    /// elision therefore keys on `proven`, and a caller reads this field only to
    /// report *which* fact it is missing.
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
/// `false` is "not proven", never "violated" — the caller keeps its check. Both
/// halves must hold, and they routinely come from different stores, which is
/// why they are asked here rather than in two places.
///
/// `max_hops` caps the difference domain's transitive composition; raising it
/// only ever proves more (it never invents a shorter path), so it trades compile
/// time for reach and never soundness.
pub fn discharge(o: &Obligation, s: Stores<'_>, max_hops: u32) -> bool {
    verdict(o, s, max_hops).proven()
}

/// [`discharge`], keeping the two halves apart — for a caller that reports
/// *why* an access kept its check.
pub fn verdict(o: &Obligation, s: Stores<'_>, max_hops: u32) -> Verdict {
    Verdict {
        upper: upper_holds(o, s, max_hops),
        lower: lower_holds(o, s, max_hops),
    }
}

/// The upper half: `index < bound`.
///
/// Both forms of [`Bound`] are the same query against a different subtrahend.
/// Against a term `len` it is `index − len ≤ −1 − off`; against a constant `n`
/// it is `index − κ0 ≤ n − 1 − off`, because `x − κ0` **is** `x`. So a constant
/// length needs no separate machinery — it is the same difference taken against
/// zero, which is also why an interval on the index alone discharges it.
fn upper_holds(o: &Obligation, s: Stores<'_>, max_hops: u32) -> bool {
    let (lo_key, limit) = match o.bound {
        Bound::Key(len) => (len, sub(-1, o.index.off)),
        Bound::Const(n) => (SENTINEL_KEY, sub(sub(n, 1), o.index.off)),
    };
    index_ub(s, &o.index, lo_key, max_hops) <= limit
}

/// The lower half: `index ≥ 0`, i.e. `κ0 − (base + shift) ≤ off`.
///
/// A caller's separate non-negativity proof belongs in [`Stores::intervals`] as
/// `[0, +∞)`, not as an extra parameter here: as an interval it composes with a
/// constant displacement and with the difference store, where a boolean beside
/// the query can only be consulted.
///
/// **Why summing two floors is legitimate here.** With a `shift`, this concludes
/// `base + shift ≥ −off` from a bound on each addend separately — the inference
/// `a ≥ 0 ∧ b ≥ 0 ⟹ a + b ≥ 0`, which a per-value non-negativity analysis is
/// right to refuse: on a fixed-width two's-complement machine two large
/// non-negative addends wrap to a **negative** sum in one step, with no trap, and
/// a `≥ 0` believed with no upper co-bound then licenses a genuine out-of-bounds
/// access.
///
/// This module always has the upper co-bound, because an elision requires
/// [`Verdict::proven`] and not this half. Together the two halves confine the
/// mathematical `base + shift` to `[−off, bound − 1 − off]` — the upper half
/// proves `base + shift ≤ bound − 1 − off` against a real limit, this half
/// proves `base + shift ≥ −off` — a window of width `bound − 1` positioned by
/// the caller's own constant. Every value in it is representable whenever
/// `bound` and `off` are, so the machine addition computes exactly the
/// mathematical sum: a wrap would mean the true sum fell outside that window,
/// contradicting one of the two proven bounds. The kernel is language-agnostic
/// and cannot see the index type, so that last premise — `bound` and `off` are
/// values the caller's index arithmetic holds — is the caller's to keep. It is
/// free for a [`Bound::Key`] naming a real length and a displacement read off
/// the source.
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
/// displacement (the caller folds that into the limit it compares against).
fn index_ub(s: Stores<'_>, index: &Index, lo: u32, max_hops: u32) -> i128 {
    match index.shift {
        None => diff_ub(s, index.base, lo, max_hops),
        Some(sh) => sum_ub(s, [index.base, sh], lo, max_hops),
    }
}

/// The tightest provable bound on `(a + b) − lo` — a **three-term** question,
/// answered in a domain that can only *store* two-term relations.
///
/// Since κ0 is the constant zero, the sum splits into two ordinary differences,
/// two ways:
///
/// ```text
///   (a + b) − lo  =  (a − κ0) + (b − lo)  =  (b − κ0) + (a − lo)
/// ```
///
/// Either bounds it, so the answer is the **min** of the two: whichever addend
/// the state happens to relate to `lo` does the work and the other is bounded
/// against zero. That is the cancellation `buf[i + k]` against a
/// `buf.length ≥ k + C` needs, with no three-variable fact ever held.
///
/// Sound as abstract `i128` arithmetic on its own, but **wrap-safe only as the
/// upper half of a discharge**: it is what bounds the sum from above, and the
/// mirrored split in `lower_holds` — which bounds the same sum from below — is
/// wrap-safe *because* this one runs beside it. Neither half licenses eliding a
/// machine-level check alone; the co-proof is written on `lower_holds`.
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
/// The relational store answers it directly; the interval store answers it as
/// `hi ≤ interval_hi(hi)` and `lo ≥ interval_lo(lo)`, hence
/// `hi − lo ≤ interval_hi(hi) − interval_lo(lo)`. Both are sound upper bounds,
/// so the tightest is their minimum — and either may be the only finite one.
///
/// [`POS_INF`] is "nothing proven", and **both** stores' ⊥ reports exactly that
/// rather than the [`NEG_INF`] its lattice position would suggest: an empty
/// interval on either endpoint, and a difference store the query found
/// unsatisfiable. The refusal has to be symmetric — a vacuous discharge is
/// worth the same nothing whichever store it came from, and costs the same
/// silently unguarded write — so neither half may be trusted for being the one
/// that answered in numbers. See [`Stores::intervals`] and [`Stores::diffs`].
///
/// The two stores still answer independently, so a ⊥ on one side costs nothing
/// the other was carrying: it simply adds no bound of its own.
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
    s.intervals.get(&key).copied().unwrap_or_else(Interval::top)
}

/// Add two bounds, with **unproven dominating**: [`POS_INF`] on either side
/// yields [`POS_INF`]. Saturating otherwise, so an abstract bound that overflows
/// `i128` becomes "unbounded" rather than wrapping into a tighter lie.
fn add(a: i128, b: i128) -> i128 {
    if a == POS_INF || b == POS_INF {
        POS_INF
    } else {
        a.saturating_add(b)
    }
}

/// `a − b` for the *limit* side of a comparison, saturating. A limit that
/// overflows to [`NEG_INF`] is one no bound clears, which is the conservative
/// direction.
fn sub(a: i128, b: i128) -> i128 {
    a.saturating_sub(b)
}

#[cfg(test)]
mod tests;
