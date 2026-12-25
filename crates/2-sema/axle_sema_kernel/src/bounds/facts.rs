//! The per-term fact store — many sources deposit, one reader decides.
//!
//! [`super::Stores`] composes an interval store with a difference store and
//! answers `0 ≤ index < bound` from both at once. This module is the other half
//! of that arrangement: the thing that *fills* the interval store, and the
//! readers that make "is this term non-negative?" a **lookup** rather than an
//! analysis.
//!
//! # Why depositing beats proving
//!
//! A non-negativity proof is cheap to write and easy to write twice. Each copy
//! picks its own arithmetic — one trusts a literal initialiser, one runs an
//! interval fixpoint, one a syntactic least fixpoint over definitions — and the
//! copies then disagree on the cases their arithmetics differ on, silently,
//! because each stamps its own answer somewhere else. The disagreement is not
//! visible at any single site.
//!
//! [`FactStore`] inverts that: a source **deposits** what it proved, in the one
//! vocabulary the two stores share, and [`is_nonneg`] answers the question from
//! the deposits. Two sources that each prove half a bracket produce the whole
//! bracket, which neither concluded; and a source that stops depositing costs
//! precision, never soundness. There is exactly one arithmetic — `super::diff_ub`
//! against κ0 — so "non-negative" and "the lower half of a discharged
//! obligation" cannot drift apart: they are the same call.
//!
//! # ⊥ is stored and is never a proof
//!
//! [`FactStore::meet_in`] intersects, so two sources can contradict each other
//! and produce ⊥. The contradiction is real information — it means the caller's
//! own passes disagree, which is a defect worth reporting
//! ([`FactStore::contradictions`]) — so it is **kept**. It is also never read as
//! a proof: [`super::Stores`] refuses the vacuous discharge a ⊥ would license,
//! and so does every reader here. The two representations of "nothing" collapse
//! at the door: a crossed `Range { lo: 5, hi: 3 }` handed to [`FactStore::meet_in`]
//! reaches the interval store through its one insertion door, which normalises
//! it to [`Interval::Empty`], so the store never holds a range that denotes no
//! value yet answers questions as if it denoted some.
//!
//! Pure, language-agnostic mechanism (L0, R-09): keys are opaque `u32`s in the
//! caller's numbering and a source is an opaque [`SourceTag`].

use std::borrow::Cow;
use std::collections::BTreeMap;

use axle_interval::{Interval, NEG_INF, POS_INF};

use super::{bound_of, diff_ub, Intervals, Stores};
use crate::provenance::{Proven, SourceTag, Why};
use crate::relational::{
    query_diff_bound_traced, tighten, BudgetUse, Dbc, DiffBound, DiffKey, SENTINEL_KEY,
};

/// What is known about one term, and who last narrowed it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TermFact {
    /// The proven interval — ⊤ for a term nothing has deposited on, ⊥ for one
    /// whose deposits contradict each other.
    pub interval: Interval,
    /// The deposit that last tightened it.
    pub source: SourceTag,
}

/// Per-term interval facts, accumulated by intersection.
///
/// A deposit never loosens what is already known, so the order sources run in
/// cannot change the facts — only which source is *credited* for the current
/// bound, which is deliberately the last one that moved it (see
/// [`FactStore::source_of`]).
///
/// Entry / exit invariants: ⊤ is never stored (an absent key **is** ⊤, the
/// convention [`Intervals`] already runs on), every stored range satisfies
/// `lo ≤ hi` (the store's insertion door normalises a crossed one to ⊥), and
/// every stored key has a source.
#[derive(Clone, Debug, Default)]
pub struct FactStore {
    /// The view [`Stores`] consumes. Holds no ⊤ entry and no crossed range.
    intervals: Intervals,
    /// The deposit credited with each stored key's current bound.
    sources: BTreeMap<u32, SourceTag>,
}

impl FactStore {
    /// An empty store: every term ⊤, nothing proven.
    pub fn new() -> Self {
        FactStore::default()
    }

    /// Deposit `interval` for `key`, **intersecting** it with what is known.
    ///
    /// Never loosens: a source that proves `x ≥ 0` and a source that proves
    /// `x ≤ 7` leave `[0, 7]` behind, which neither of them concluded and which
    /// is what makes an upper-bound obligation dischargeable from a floor one
    /// pass proved and a ceiling another did.
    ///
    /// A deposit that changes nothing — ⊤, or a bound already implied — leaves
    /// the store *and* the credited source untouched, so a pass that re-asserts
    /// a known fact does not take credit for it.
    ///
    /// A crossed `Range { lo, hi }` with `lo > hi` denotes no value; the store's
    /// insertion door normalises it to [`Interval::Empty`] rather than keeping a
    /// bound that is both meaningless and *tighter* than any real one, which the
    /// readers refuse anyway.
    pub fn meet_in(&mut self, key: u32, interval: Interval, source: SourceTag) {
        let before = self.get(key);
        let after = before.meet(interval);
        if after == before {
            return;
        }
        self.intervals.insert(key, after);
        self.sources.insert(key, source);
    }

    /// The current interval for `key` — ⊤ when nothing has been deposited.
    pub fn get(&self, key: u32) -> Interval {
        self.intervals
            .get(key)
            .copied()
            .unwrap_or_else(Interval::top)
    }

    /// The current fact for `key`, or `None` when no deposit ever moved it.
    pub fn fact(&self, key: u32) -> Option<TermFact> {
        let interval = *self.intervals.get(key)?;
        let source = *self.sources.get(&key)?;
        Some(TermFact { interval, source })
    }

    /// The deposit credited with `key`'s current bound — the last one that
    /// tightened it, which is the one whose withdrawal would loosen the answer.
    ///
    /// Deliberately **not** order-independent, unlike the interval itself: a
    /// bound reached by two sources in sequence has no single author, and
    /// naming the last narrower is the reading a diagnostic can act on.
    pub fn source_of(&self, key: u32) -> Option<SourceTag> {
        self.sources.get(&key).copied()
    }

    /// The view [`Stores`] consumes.
    pub fn intervals(&self) -> &Intervals {
        &self.intervals
    }

    /// Every key whose deposits contradict each other, with the source that
    /// closed the contradiction.
    ///
    /// Two sound sources cannot contradict each other about the same term, so a
    /// non-empty result is a defect in one of them — reportable at the caller,
    /// where the tags mean something. It costs no precision either way: a ⊥ term
    /// proves nothing here, exactly like an absent one.
    pub fn contradictions(&self) -> Vec<(u32, SourceTag)> {
        self.intervals
            .iter()
            .filter(|(_, iv)| iv.is_empty())
            .filter_map(|(&k, _)| self.source_of(k).map(|s| (k, s)))
            .collect()
    }

    /// The two stores paired for a query, this one supplying the intervals.
    pub fn with<'a>(&'a self, diffs: &'a Dbc) -> Stores<'a> {
        Stores {
            intervals: &self.intervals,
            diffs,
        }
    }
}

/// The deposits restated as κ0 edges, merged onto `s.diffs`.
///
/// [`super::diff_ub`] reads the two stores side by side and keeps the tighter
/// answer; it never walks *through* an interval. So a floor deposited on `t2`
/// and a relation `t1 ≥ t2` prove `t1 ≥ 0` only if the deposit also exists as
/// an edge the walk can follow — which is what the deposit means, and what the
/// contract on [`is_nonneg`] promises when it says a separate prover belongs in
/// the store "as a deposit or as a κ0 edge". Restating it as both is what makes
/// the two spellings interchangeable rather than merely comparable.
///
/// Only finite endpoints become edges: `±∞` is the absence of a bound, and ⊥
/// deposits nothing, so a contradictory term stays unproven here exactly as it
/// does through [`bound_of`].
///
/// With no relation to walk onto, a deposit's edge could only restate what
/// [`super::diff_ub`] reads off the interval itself, so the store is handed back
/// as it is. That is the shape of every question about one term alone.
fn with_deposits_as_edges(s: Stores<'_>) -> Cow<'_, Dbc> {
    if s.diffs.is_empty() {
        return Cow::Borrowed(s.diffs);
    }

    let mut merged = s.diffs.clone();
    for (&key, iv) in s.intervals.iter() {
        let Interval::Range { lo, hi } = *iv else {
            continue;
        };
        if lo != NEG_INF {
            // `key ≥ lo`  ⇔  `κ0 − key ≤ −lo`
            tighten(
                &mut merged,
                DiffKey::new(SENTINEL_KEY, key),
                0i128.saturating_sub(lo),
            );
        }
        if hi != POS_INF {
            // `key ≤ hi`  ⇔  `key − κ0 ≤ hi`
            tighten(&mut merged, DiffKey::new(key, SENTINEL_KEY), hi);
        }
    }
    Cow::Owned(merged)
}

/// `true` when `key ≥ 0` is **proven** by the two stores together.
///
/// The single definition of non-negativity: `κ0 − key ≤ 0`, decided by the same
/// `diff_ub` primitive the lower half of [`super::discharge`] uses. A separate
/// prover — syntactic, interval-based or otherwise — belongs in the store as a
/// deposit ([`FactStore::meet_in`]) or as a κ0 edge, never beside this call: two
/// arithmetics answering the same question is the drift this replaces.
///
/// It differs from [`Interval::is_nonneg`] on exactly one input, and
/// deliberately: ⊥ is *vacuously* non-negative as a lattice reading and
/// **unproven** here, because the elision a vacuous answer buys applies only to
/// code that never runs while the ⊥ itself can be arrived at by accident. See
/// [`super::Stores::intervals`].
///
/// `false` is "not proven", never "negative" — the caller keeps its check.
///
/// **A report, not a licence.** This is non-negativity of the *mathematical*
/// value. A machine value can be negative where this is true, if the caller's
/// own arithmetic wrapped on the way to it; what confines the value to a
/// representable window is the **conjunction** with an upper bound, which is
/// why an elision keys on [`super::Verdict::proven`] and not on this. The
/// argument is written out on `super::lower_holds`.
#[must_use = "the verdict says whether the floor is proven; dropping it proves nothing"]
pub fn is_nonneg(key: u32, s: Stores<'_>, max_hops: u32) -> bool {
    lower_of(key, s, max_hops) >= 0
}

/// The tightest **lower** bound proven for `key`, or [`NEG_INF`] when no store
/// bounds it below.
///
/// The negation of the same `κ0 − key` question [`is_nonneg`] asks, kept as a
/// number for a caller that needs the floor itself (a narrowing, a diagnostic)
/// rather than its sign.
pub fn lower_of(key: u32, s: Stores<'_>, max_hops: u32) -> i128 {
    let merged = with_deposits_as_edges(s);
    let s = Stores {
        intervals: s.intervals,
        diffs: &merged,
    };
    let neg_lower = diff_ub(s, SENTINEL_KEY, key, max_hops);
    if neg_lower == POS_INF {
        NEG_INF
    } else {
        // Saturating: `key ≥ −c` for the bound `−key ≤ c`, and a `c` at the
        // sentinel would overflow a plain negation into a tighter lie.
        0i128.saturating_sub(neg_lower)
    }
}

/// The tightest **upper** bound proven for `key`, or [`POS_INF`] when no store
/// bounds it above.
///
/// `key − κ0` **is** `key`, so a term's ceiling is the same primitive taken in
/// the other direction — no separate machinery, and the two stores compose on
/// it exactly as they do everywhere else.
pub fn upper_of(key: u32, s: Stores<'_>, max_hops: u32) -> i128 {
    let merged = with_deposits_as_edges(s);
    diff_ub(
        Stores {
            intervals: s.intervals,
            diffs: &merged,
        },
        key,
        SENTINEL_KEY,
        max_hops,
    )
}

/// [`is_nonneg`], carrying the reason.
///
/// The boolean path stays the hot one and pays nothing for this; a caller
/// explaining a check it could not elide takes this one and learns whether the
/// fact is missing ([`Why::Unbounded`]), out of reach at this budget
/// ([`Why::HopBudgetExhausted`]), or refused because the store contradicts
/// itself ([`Why::RefusedVacuous`]) — three situations that call for three
/// different reactions and collapse into one `false` otherwise.
///
/// The value is the same one [`is_nonneg`] returns for the same store; the two
/// read the same primitives, split apart only to name which one answered.
pub fn nonneg_proof(key: u32, facts: &FactStore, diffs: &Dbc, max_hops: u32) -> Proven<bool> {
    let s = facts.with(diffs);
    // `bound_of` rather than `FactStore::get`, so κ0's own `[0, 0]` is read the
    // way every other query in this module reads it.
    let iv = bound_of(s, key);
    let by_interval = match iv {
        Interval::Empty => false,
        Interval::Range { lo, .. } => lo >= 0,
    };
    // Each store is measured **alone**, so the report names the one that
    // carried the floor. The deposits-as-edges walk is asked separately, and
    // only decides the case neither store answers on its own — which is what
    // "composed" means.
    let (bound, budget) = query_diff_bound_traced(diffs, SENTINEL_KEY, key, max_hops);
    let by_relational = matches!(bound, DiffBound::Proven(c) if c <= 0);
    // The verdict comes first; the reason explains it and never decides it.
    // Deposits that contradict the relations make the composed store
    // infeasible, so a store that answered alone can still prove nothing
    // together — and reporting the store it came from would be a proving
    // reason attached to a refusal.
    let proven = is_nonneg(key, s, max_hops);
    let why = if proven {
        match (by_interval, by_relational) {
            (true, true) => Why::Composed,
            (true, false) => Why::Interval {
                key,
                source: facts.source_of(key),
            },
            (false, true) => Why::Relational { hops: max_hops },
            // Neither store bounds the term below on its own: the proof is the
            // relational hop onto a deposited floor.
            (false, false) => Why::Composed,
        }
    } else if iv.is_empty() || bound == DiffBound::Infeasible || by_interval || by_relational {
        // A store that answers alone but not together is the contradiction
        // case, reported the same way as an outright ⊥.
        Why::RefusedVacuous { key }
    } else {
        out_of_reach_why(key, budget, max_hops)
    };
    Proven::new(proven, why)
}

/// Whether an unproven, non-contradictory answer was stopped by the hop budget
/// or by there being no path at all — the difference between "ask again with
/// more budget" and "the fact has to come from somewhere else".
fn out_of_reach_why(key: u32, budget: BudgetUse, max_hops: u32) -> Why {
    match budget {
        BudgetUse::Exhausted => Why::HopBudgetExhausted {
            hi: SENTINEL_KEY,
            lo: key,
            budget: max_hops,
        },
        BudgetUse::Converged => Why::Unbounded {
            hi: SENTINEL_KEY,
            lo: key,
        },
    }
}

#[cfg(test)]
mod tests;
