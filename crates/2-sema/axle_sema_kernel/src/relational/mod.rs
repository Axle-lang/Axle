//! Relational difference-bound domain — the between-variables layer the
//! per-value [`axle_interval`] domain cannot express.
//!
//! Pure, language-agnostic mechanism (L0, R-09): a sparse set of **difference
//! constraints** `hi − lo ≤ c` over opaque `u32` keys, and a hop-capped query
//! that composes them transitively (`i−n ≤ −1` ∧ `n−len ≤ 0` ⟹ `i−len ≤ −1`,
//! i.e. `i < len`).
//!
//! `axle_sema` maps HIR terms onto the keys and reads the query answer to stamp
//! a bounds fact; the kernel never learns what a key *means* — it holds only
//! the arithmetic of the constraint graph.
//!
//! **Encoding.** A constraint `hi − lo ≤ c` is the weighted edge `lo →(c) hi`
//! (the standard zone half-encoding). The store is a [`MapLattice`] keyed by
//! the ordered pair [`DiffKey`], valued by the upper bound [`MaxBound`], so the
//! canonical-⊤ discipline (absent pair = no constraint) and the deterministic
//! key-ordered iteration come for free — the only new code here is the two key/
//! value types and the shortest-path [`query_diff`].
//!
//! **Sparse, never eagerly closed.** The transitive closure is *not*
//! maintained (a dense zone would cost `O(V³)` per merge and densify). Only the
//! handful of seeded edges are stored; the tightest composed bound is computed
//! lazily at each stamp site by a hop-capped Bellman–Ford, `O(max_hops · E)` in
//! the seeded-edge count. Entry/exit invariant: the store is a canonical
//! [`MapLattice`] at all times; a query never mutates it.
//!
//! **Two terms, never three.** A constraint over a *sum* of tracked terms
//! (`a + b ≤ c`) is not expressible here and is not answered here either: since
//! κ0 is the constant zero it splits into two ordinary differences, and the
//! split belongs where the other store can join in — [`crate::bounds`], which
//! composes each half with the interval domain and pairs the two directions of
//! the split into the one obligation that makes them wrap-safe. A split
//! computed against this store alone answers only half a question.

use axle_interval::{NEG_INF, POS_INF};

use crate::dataflow::lattice::Lattice;
use crate::dataflow::lattice::MapLattice;

mod access_fact;
mod coincident;
mod feasibility;
mod gated;
mod graph;
mod guarantee;
mod keys;
mod rows;
mod step;
mod summary;
mod windows;
mod zone;
pub use access_fact::checked_access_edges;
pub use coincident::CoincidentKeys;
pub use gated::{
    bound_clamp, bound_mask, bound_quotient, floor_extremum, grown_edges, Clamp, Extremum, Gate,
};
pub use graph::{Graph, Row};
pub use guarantee::loosest_guarantee;
pub use keys::{KeyIntern, SENTINEL_KEY};
pub use rows::StoreRows;
pub use step::shifted_wrapping_edges;
pub use summary::{
    close_over, instantiate_into, intersect, rename, summarize, tighten_into, KeyClosure,
};
pub use windows::TypeWindows;
pub use zone::{
    eliminate_key, forget_keys, lower_edges, meet_pinned, pin_pairs, scale_bound, shifted_edges,
    tighten, tighten_all, widen_pinned, ScaleOutcome, Scaling,
};

/// An ordered variable pair naming the difference `hi − lo`. The key of the
/// constraint `hi − lo ≤ c` — equivalently the edge `lo →(c) hi`. `Ord`-derived
/// so it is a valid [`MapLattice`] key; the kernel never interprets the ids.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct DiffKey {
    /// The minuend — the head of the difference `hi − lo` (edge target).
    pub hi: u32,
    /// The subtrahend — the base of the difference (edge source).
    pub lo: u32,
}

impl DiffKey {
    /// The constraint / edge `hi − lo ≤ c`.
    pub fn new(hi: u32, lo: u32) -> Self {
        DiffKey { hi, lo }
    }
}

/// The upper bound `c` of a constraint `hi − lo ≤ c`, as a lattice scalar over
/// `i128` (sharing the [`axle_interval`] ∓∞ sentinels).
///
/// A **weaker** (larger) bound is **higher** in the lattice: ⊤ = [`POS_INF`]
/// (no constraint, the [`MapLattice`] absent default) and ⊥ = [`NEG_INF`] (a
/// contradictory difference).
///
/// A control-flow merge therefore takes the **max** (only a bound proven on
/// *both* paths survives, and the looser of the two bounds it), and a bound
/// that loosens under widening jumps straight to ⊤ and is dropped — the exact
/// discipline [`MapLattice`] already property-tests as terminating.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MaxBound {
    /// The bound `c`, or one of the [`NEG_INF`] / [`POS_INF`] sentinels.
    pub limit: i128,
}

impl Lattice for MaxBound {
    /// ⊥ — a contradiction (`hi − lo ≤ −∞`, unsatisfiable).
    fn bottom() -> Self {
        MaxBound { limit: NEG_INF }
    }

    /// ⊤ — no constraint (`hi − lo ≤ +∞`), the absent-key default.
    fn top() -> Self {
        MaxBound { limit: POS_INF }
    }

    /// A merge keeps the **looser** bound — the one provable on both incoming
    /// paths. An edge present on only one path reads ⊤ on the other, so its
    /// join is ⊤ and [`MapLattice`] drops it.
    fn join(&self, other: &Self) -> Self {
        MaxBound {
            limit: self.limit.max(other.limit),
        }
    }

    /// `self ⊑ other` iff `self` is at least as **tight** (a smaller bound is
    /// more precise, lower in the lattice).
    fn le(&self, other: &Self) -> bool {
        self.limit <= other.limit
    }

    /// A loosening bound jumps to ⊤ in one step (dropped), so an ascending
    /// chain of difference bounds cannot climb forever: each key's bound moves
    /// `NEG_INF → finite → POS_INF` at most, and the key set is caller-bounded.
    fn widen(&self, other: &Self) -> Self {
        if other.limit > self.limit {
            MaxBound { limit: POS_INF }
        } else {
            *self
        }
    }
}

/// A sparse difference-bound environment: the seeded constraints `hi − lo ≤ c`,
/// backed by the kernel's canonical map lattice.
pub type Dbc = MapLattice<DiffKey, MaxBound>;

/// The tightest bound on `hi − lo` provable from the seeded edges within
/// `max_hops` composition steps, by shortest path in the constraint graph:
/// edge `lo →(c) hi` means `hi − lo ≤ c`, a path **sums** its weights
/// (saturating), and the tightest bound is the **min** over paths. Returns
/// [`POS_INF`] when no path of `≤ max_hops` edges connects `lo` to `hi` —
/// "nothing proven", the conservative answer a caller must read as *keep the
/// check*.
///
/// Hop-capping only ever *raises* the answer (it removes longer paths, never
/// invents a shorter one), so the result is always a **sound** upper bound:
/// `hi − lo ≤ query_diff(..)` holds whenever the seeds do. Complexity
/// `O(max_hops · E)` in the seeded-edge count `E`.
///
/// Asking for *many* bounds sharing one `lo` — a summary row, a closure, a
/// pre-merge pin — should go through [`relax_from`] instead: one relaxation
/// yields the whole row, where N `query_diff` calls redo the same walk N times.
/// Asking this question of a **contradictory** store yields a number like any
/// other — see [`query_diff_bound`], which a caller about to elide a check must
/// use instead.
pub fn query_diff(dbc: &Dbc, hi: u32, lo: u32, max_hops: u32) -> i128 {
    if hi == lo {
        return 0;
    }
    row_bound(&relax_from(dbc, lo, max_hops), hi)
}

/// What the constraint store proves about `hi − lo`, with *nothing proven* and
/// *the store contradicts itself* told apart.
///
/// [`query_diff`] answers the constraint graph literally, which is the right
/// contract for the graph algebra built on it (a summary projection, a closure,
/// a pin all want the number the edges give).
///
/// It is the wrong contract for a **proof**: an unsatisfiable state entails
/// every bound, so read as a number it discharges every obligation naming the
/// key — the vacuous reading [`crate::bounds`] refuses on the interval side and
/// must refuse here too.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DiffBound {
    /// A sound upper bound on `hi − lo`, from a satisfiable set of constraints.
    Proven(i128),
    /// No walk of `≤ max_hops` edges connects `lo` to `hi` — ⊤, keep the check.
    Unproven,
    /// The constraints reachable from `lo` are unsatisfiable, so they prove
    /// nothing at all.
    Infeasible,
}

/// [`query_diff`] as a proof rather than a number: the same shortest-path
/// answer, except that a contradictory store reports
/// [`DiffBound::Infeasible`] instead of the arbitrarily tight bound it entails.
///
/// # What counts as contradictory, and what does not
///
/// Two witnesses, both read off the one relaxation this already runs, and both
/// **exact** — neither can fire on a satisfiable store:
///
/// * a distance at ⊥ ([`NEG_INF`]) — a `MaxBound(NEG_INF)` edge composed into
///   the walk, i.e. `hi − lo ≤ −∞`, satisfiable by nothing;
/// * the source's own distance below zero — a walk `lo → … → lo` of negative
///   total weight, which reads `lo − lo ≤ c < 0`, i.e. `0 < 0`.
///
/// A negative cycle that the row never routes *through its source* is not
/// detected: within the hop budget it yields a finite bound, genuinely entailed
/// by the (unsatisfiable) constraint set.
///
/// Detecting every one of those is a whole-store feasibility check, `O(V · E)`
/// at every discharge site; the two witnesses above are free. So this narrows
/// the vacuous reading to what a single row can see, and does not claim to
/// close it.
///
/// A store that relates nothing answers without laying out a graph.
pub fn query_diff_bound(dbc: &Dbc, hi: u32, lo: u32, max_hops: u32) -> DiffBound {
    if hi != lo && dbc.is_empty() {
        return DiffBound::Unproven;
    }
    query_diff_bound_traced(dbc, hi, lo, max_hops).0
}

/// What stopped a bounded relaxation.
///
/// Read beside a [`DiffBound::Unproven`], this is the difference between "ask
/// again with more budget" and "no budget helps": an answer the *budget* cut
/// short may tighten under a larger one, an answer that **converged** cannot.
///
/// Both collapse to [`POS_INF`] in the numeric API, which is why a caller that
/// wants to retry has to be told here.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BudgetUse {
    /// A round improved nothing, so the row is the exact transitive closure
    /// from its source: every further hop is a hop with nothing to do.
    Converged,
    /// The relaxation stopped because the hop budget ran out while it was
    /// still improving distances. A zero budget always reads as this — no
    /// composition was attempted at all.
    Exhausted,
}

/// [`query_diff_bound`], also reporting what stopped the walk.
///
/// The hot path takes [`query_diff_bound`] and pays nothing for the extra
/// answer; a caller building a diagnostic — *why* was this check not elided? —
/// takes this one, and gets [`BudgetUse::Exhausted`] instead of having to guess
/// whether a wider budget was the missing ingredient.
///
/// The degenerate `hi == lo` answer needs no walk, so it converges by
/// definition.
pub fn query_diff_bound_traced(
    dbc: &Dbc,
    hi: u32,
    lo: u32,
    max_hops: u32,
) -> (DiffBound, BudgetUse) {
    if hi == lo {
        return (DiffBound::Proven(0), BudgetUse::Converged);
    }
    let (row, budget) = relax_from_traced(dbc, lo, max_hops);
    if row.reaches_bottom() || row_bound(&row, lo) < 0 {
        return (DiffBound::Infeasible, budget);
    }
    (
        row.get(hi).map_or(DiffBound::Unproven, DiffBound::Proven),
        budget,
    )
}

/// **One** bounded Bellman–Ford from `lo`, yielding the tightest bound on
/// `v − lo` for *every* reachable `v` at once — the row of the difference matrix
/// with `lo` as subtrahend. An absent `v` is [`POS_INF`] (nothing proven); read
/// it with [`row_bound`].
///
/// A one-shot row over a store read once: it lays the store out as a [`Graph`]
/// and relaxes it ([`Graph::relax`]). [`query_diff`] reads it; [`summarize`],
/// [`close_over`] and [`pin_pairs`] relax one shared [`Graph`] instead.
///
/// One relaxation answers every target from its source, so a `K × K` closure
/// costs `K` relaxations rather than `K²` pair queries. A round touches only
/// the edges leaving a node the previous round improved — at most every edge,
/// so a relaxation is `O(max_hops · E)` in the worst case and stops at the
/// first round that improves nothing.
///
/// The answers equal a per-pair query's: the ≤ `max_hops`-edge shortest path
/// to every node, which is what a per-pair query computes for its one node.
///
/// **Each round reads the previous round's distances**, so after `k` rounds
/// `dist[v]` is exactly the tightest bound composable from a walk of **≤ k
/// edges** — no more.
///
/// Relaxing in place instead would let one round cascade an arbitrarily long
/// chain whenever the edge iteration order happened to run along it, making the
/// answer depend on how the caller numbered its keys: the same program could
/// elide a check or not according to the order terms were interned. An
/// optimisation that flickers with an unrelated implementation detail is
/// untestable, so the hop budget is a real budget.
///
/// Several rows over one unchanged store should share a [`Graph`] instead: it
/// is the layout this builds and discards on every call.
pub fn relax_from(dbc: &Dbc, lo: u32, max_hops: u32) -> Row {
    relax_from_traced(dbc, lo, max_hops).0
}

/// [`relax_from`], also reporting whether the row is the exact closure or a
/// budget-truncated prefix of it — see [`BudgetUse`].
///
/// The distinction is free here and unrecoverable afterwards: a row that stops
/// improving is complete, and one that stopped at the last round is a
/// *snapshot*, but both are the same [`Row`].
pub fn relax_from_traced(dbc: &Dbc, lo: u32, max_hops: u32) -> (Row, BudgetUse) {
    Graph::of(dbc).relax(lo, max_hops)
}

/// Read `hi`'s bound out of a [`relax_from`] row: the stored distance, or
/// [`POS_INF`] when `hi` was not reached (nothing proven — keep the check).
///
/// Note this does **not** special-case `hi == lo` the way [`query_diff`] does. A
/// row's own source reads `0` unless a negative cycle through it tightened the
/// entry, in which case the state is contradictory (the path is infeasible) and
/// the tighter value is what the graph actually says.
pub fn row_bound(row: &Row, hi: u32) -> i128 {
    row.get(hi).unwrap_or(POS_INF)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod soundness_tests;
