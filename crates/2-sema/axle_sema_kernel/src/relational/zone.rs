//! The zone transfers — how a [`Dbc`] *changes* as an analysis walks a program,
//! as opposed to [the domain itself](super) (the edges, and the query that
//! composes them).
//!
//! Each operation is stated once, key-opaque, so `axle_sema` sequences them
//! instead of re-deriving the algebra (L0, R-09). Three groups:
//!
//! - **narrow** — [`tighten`] (one edge) and [`tighten_all`] (a batch): absorb a
//!   proven difference, keeping the tighter bound. Never loosens.
//! - **forget** — [`forget_keys`] (drop a variable's relations outright) and
//!   [`eliminate_key`] (the *exact* projection: compose the paths through it
//!   into direct edges first, so a transitive bound survives the kill).
//! - **re-assert** — [`shifted_edges`] (the `x := x + c` transfer for a quantity
//!   that cannot wrap; a machine integer takes [`super::shifted_wrapping_edges`]) and
//!   [`lower_edges`] (the half of a variable's relations that survives a
//!   monotone change), both read from the pre-kill state and re-applied after.
//!
//! [`pin_pairs`] sits apart: it materialises transitively provable bounds as
//! **stored** edges so they survive the sparse domain's *syntactic* merge. A
//! precision operation: it changes what a capped query reaches, never what the
//! state means.
//!
//! [`scale_bound`] is the one transfer that can *fail*: `target := base · k + c` is
//! order-preserving only over a range of `base`, so it discharges its own premises
//! and reports whether it applied.
//!
//! **Soundness direction.** A must-analysis elides a check only on a proven bound,
//! so *loosening* is always safe and *tightening* must be justified.
//! `forget_keys` / `lower_edges` only loosen; `tighten` / `tighten_all` narrow
//! toward a bound the caller proved; `eliminate_key` / `pin_pairs` add only bounds
//! the graph entails. None invents a bound the seeds do not support.

use std::borrow::Borrow;

use axle_common::IntKind;
use axle_interval::{sat_add, sat_sub};

use crate::dataflow::lattice::{Lattice, Lifted};
use crate::dataflow::meet_all;
use crate::relational::{
    relax_from, row_bound, CoincidentKeys, Dbc, DiffKey, Graph, MaxBound, SENTINEL_KEY,
};

/// Narrow the bound on `dk` toward `c`, keeping the **tighter** of the current and
/// new bound: the single-edge meet every seed, guard and summary goes through, so
/// a looser bound never clobbers a tighter one.
///
/// Answers whether the bound narrowed.
pub fn tighten(dbc: &mut Dbc, dk: DiffKey, c: i128) -> bool {
    let narrows = c < dbc.get(&dk).limit;
    if narrows {
        dbc.set(dk, MaxBound { limit: c });
    }
    narrows
}

/// [`tighten`] over a batch of edges. A plain `Dbc::set` loop lets two edges
/// over the **same** [`DiffKey`] clobber each other by arrival order (a looser
/// `mask ≤ cap` overwriting `mask ≤ cap − 1`); folding through [`tighten`]
/// takes the minimum, the only correct reading of "these are all proven".
pub fn tighten_all(dbc: &mut Dbc, edges: &[(DiffKey, MaxBound)]) {
    for &(dk, mb) in edges {
        tighten(dbc, dk, mb.limit);
    }
}

/// Forget every key in `keys`: drop each edge naming one, which reads as ⊤ from
/// then on. The standard zone transfer for a reassigned variable;
/// it only **loosens**, so it is always sound.
pub fn forget_keys(dbc: &mut Dbc, keys: &[u32]) {
    if keys.is_empty() {
        return;
    }
    dbc.retain(|edge, _| !keys.contains(&edge.hi) && !keys.contains(&edge.lo));
}

/// Existentially eliminate `key`, preserving every implied constraint that does
/// **not** mention it: each incoming edge `x →(a) key` composes with each outgoing
/// `key →(b) y` into `x →(a+b) y` (saturating), the single-variable
/// Fourier–Motzkin step, then [`forget_keys`] removes `key`.
///
/// Unlike [`forget_keys`], which loses every bound routed through `key`, this
/// is exact for one variable in a system without a negative cycle
/// (`query_diff(a, b, ·)` is unchanged for surviving `a, b`) and only adds
/// **true** bounds.
///
/// Its use is a rebind `key := other`: `parent ≤ key ≤ len` becomes
/// `parent ≤ len` before the write kills `key`, so the sparse merge keeps it.
pub fn eliminate_key(dbc: &mut Dbc, key: u32) {
    // Snapshot edges into and out of `key` (not its self-edge) before mutating.
    let incoming: Vec<(u32, i128)> = dbc
        .iter()
        .filter(|(k, _)| k.hi == key && k.lo != key)
        .map(|(k, v)| (k.lo, v.limit))
        .collect();
    let outgoing: Vec<(u32, i128)> = dbc
        .iter()
        .filter(|(k, _)| k.lo == key && k.hi != key)
        .map(|(k, v)| (k.hi, v.limit))
        .collect();
    for &(x, a) in &incoming {
        for &(y, b) in &outgoing {
            // `y − x ≤ a + b`; skip `x == y`, which proves nothing and would plant a self-edge.
            if x != y {
                tighten(dbc, DiffKey::new(y, x), sat_add(a, b));
            }
        }
    }
    forget_keys(dbc, &[key]);
}

/// The edges `key := key + delta` produces, read from the pre-update state for the
/// caller to re-assert **after** forgetting `key`: `key − Y ≤ b` becomes
/// `b + delta`, `Y − key ≤ b` becomes `b − delta` (saturating). The textbook zone
/// transfer.
///
/// Computed in unbounded integers: exact for a quantity that cannot wrap (a
/// container's size), **false for a fixed-width variable**, which takes
/// [`super::shifted_wrapping_edges`].
pub fn shifted_edges(dbc: &Dbc, key: u32, delta: i128) -> Vec<(DiffKey, MaxBound)> {
    let mut out = Vec::new();
    for (dk, mb) in dbc.iter() {
        if dk.hi == key && dk.lo != key {
            out.push((
                *dk,
                MaxBound {
                    limit: sat_add(mb.limit, delta),
                },
            ));
        } else if dk.lo == key && dk.hi != key {
            out.push((
                *dk,
                MaxBound {
                    limit: sat_sub(mb.limit, delta),
                },
            ));
        }
    }
    out
}

/// The edges naming `key` as the **subtrahend** (every `x − key ≤ c`), for the
/// caller to re-assert after a kill: the half of `key`'s relations surviving a
/// change known only to move it **upward**. `x ≤ key_old ≤ key_new` keeps a lower
/// edge; an *upper* edge `key − y ≤ c` may no longer hold and is not returned.
///
/// Used for a call that is "monotone but unquantified": forget the key, re-assert
/// these.
///
/// Sound as a subset of what held, given the caller's monotonicity claim.
pub fn lower_edges(dbc: &Dbc, key: u32) -> Vec<(DiffKey, MaxBound)> {
    dbc.iter()
        .filter(|(k, _)| k.lo == key && k.hi != key)
        .map(|(&k, &v)| (k, v))
        .collect()
}

/// The affine scaling [`scale_bound`] is asked about: `target := base · k + c`
/// computed in a machine integer of `kind`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Scaling {
    /// The key assigned.
    pub target: u32,
    /// The key scaled.
    pub base: u32,
    /// The multiplier.
    pub k: i128,
    /// The constant added.
    pub c: i128,
    /// The integer type of `target`, whose maximum the product must stay under.
    pub kind: IntKind,
}

/// The premises [`scale_bound`] discharged, or the one that refused it; traced,
/// since a silent refusal and an unrecognised scaling look alike from the state.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScaleOutcome {
    /// Both premises held; the bounds are now stored.
    Applied,
    /// `target` is `base` itself (`i := 2·i + 1`): the edges describe the new
    /// value against the old one, and over a single key they would be a negative
    /// self-edge, a contradiction that proves everything. Nothing is stored.
    TargetIsOperand,
    /// `base` is not provably `≥ 0`, so the scaling may run the other way.
    BaseMayBeNegative,
    /// `base` has no proven ceiling low enough to keep `base · k + c` inside the
    /// target's integer type. Carries the ceiling found (`POS_INF` when there is
    /// none) and the largest one that would have been accepted.
    MayOverflow { ceiling: i128, headroom: i128 },
    /// The scaling is not of the form this transfer proves anything about
    /// (`k < 1` or `c < 0`), so nothing is stored.
    InvalidScaling {
        /// The multiplier received.
        k: i128,
        /// The constant received.
        c: i128,
    },
}

/// Record what an affine scaling `target := base · k + c` (`k ≥ 1`, `c ≥ 0`)
/// proves about `target`: `target ≥ base + c`, and hence `target ≥ c ≥ 0`.
///
/// The upper companion (`target ≤ base · k + c`) needs the product itself and is
/// not a difference bound, so only the lower half is expressible: the half a
/// bounds proof is short of.
///
/// # Both premises are checked against `dbc`
///
/// * **`base ≥ 0`.** For a negative base the scaling reverses and every edge is false.
/// * **`base · k + c` does not overflow.** A wrapped product is *negative*, the
///   opposite of what this asserts, and satisfies any `target < len` later paired
///   with it. The state must prove a **constant** ceiling on `base` keeping the
///   result in range; `ceiling_hops` is separate because that chain runs out to
///   κ0.
///
/// Either unproven ⟹ nothing is stored and the caller keeps its check.
///
/// # Soundness
/// Both edges follow from the premises alone (`base · k + c ≥ base + c ≥ c ≥ 0`).
///
/// # Refusal
/// `k < 1` or `c < 0` yields [`ScaleOutcome::InvalidScaling`] and stores nothing:
/// the relation inverts there. It is a *value*, not an assertion, since `k == 0`
/// also divides the headroom computation and a `debug_assert` is compiled out of
/// exactly the build where that division would run.
pub fn scale_bound(
    dbc: &mut Dbc,
    scaling: Scaling,
    max_hops: u32,
    ceiling_hops: u32,
) -> ScaleOutcome {
    let Scaling {
        target,
        base,
        k,
        c,
        kind,
    } = scaling;
    // Decided before anything is read or written: the premises and the headroom divisor.
    if k < 1 || c < 0 {
        return ScaleOutcome::InvalidScaling { k, c };
    }
    if let Err(refusal) = CoincidentKeys::check(target, base) {
        return refusal.into();
    }

    // `base ≥ 0`  ⟺  `κ0 − base ≤ 0`.
    if row_bound(&relax_from(dbc, base, max_hops), SENTINEL_KEY) > 0 {
        return ScaleOutcome::BaseMayBeNegative;
    }
    // `c ≥ 0` and `kind.max() ≥ 0`: the subtraction cannot overflow.
    let headroom = (kind.max() - c) / k;
    let ceiling = row_bound(&relax_from(dbc, SENTINEL_KEY, ceiling_hops), base);
    if ceiling > headroom {
        return ScaleOutcome::MayOverflow { ceiling, headroom };
    }

    // `target ≥ base + c`  ⟺  `base − target ≤ −c`.
    tighten(dbc, DiffKey::new(base, target), -c);

    // `target ≥ c ≥ 0`  ⟺  `κ0 − target ≤ −c`.
    tighten(dbc, DiffKey::new(SENTINEL_KEY, target), -c);
    ScaleOutcome::Applied
}

/// Materialise, as **stored** edges, every `hi − lo ≤ 0` the state proves
/// transitively for `hi ∈ his`, `lo ∈ los`: a targeted closure of one rectangle.
///
/// # Why stored is not the same as provable
/// The merge is *syntactic* ([`crate::dataflow::lattice::MapLattice::join`] compares stored keys). A
/// relation held directly on one path and transitively on another (via κ0, a
/// counter chain, a bridging term) has two spellings, so the join drops it though
/// both paths prove it. Pinning it as a one-hop edge on each incoming state
/// *before* the merge makes the join see it; this carries a loop-carried
/// `idx < len` across a header.
///
/// # Cost
/// One [`relax_from`] per `lo` an edge leaves: `O(|los| · max_hops · E)`, confined
/// to the chosen rectangle, so a function with no index/bound pair pays nothing.
///
/// # Soundness
/// Only a **proven** bound (`q ≤ 0`) is pinned, from a sound [`relax_from`] answer.
/// Contrast [`super::close_over`], which pins every bound among a key set at its
/// exact value; this is the cheap directed form.
pub fn pin_pairs(dbc: &mut Dbc, his: &[u32], los: &[u32], max_hops: u32) {
    if his.is_empty() || los.is_empty() {
        return;
    }
    let mut graph = Graph::of(dbc);
    pin_pairs_on(dbc, &mut graph, his, los, max_hops);
}

/// [`pin_pairs`] over a graph already laid out for `dbc`, kept in step with every
/// pinned edge, so several rectangles lay it out once.
fn pin_pairs_on(dbc: &mut Dbc, graph: &mut Graph, his: &[u32], los: &[u32], max_hops: u32) {
    // Each row reads the store as earlier rows left it; tightenings mirror into the graph.
    for &lo in los {
        if !graph.leads_out_of(lo) {
            continue;
        }
        // One relaxation yields `hi − lo` for every `hi`.
        let (row, _) = graph.relax(lo, max_hops);
        let mut stale = false;
        for &hi in his {
            if hi == lo {
                continue;
            }
            let q = row_bound(&row, hi);
            let dk = DiffKey::new(hi, lo);
            if q <= 0 && tighten(dbc, dk, q) {
                stale |= !graph.tighten(dk, q);
            }
        }
        if stale {
            *graph = Graph::of(dbc);
        }
    }
}

/// Meet a set of lifted states after pinning each one's `his × los` rectangle —
/// [`pin_pairs`] on every reached input, then the lattice meet.
///
/// The order matters: [`crate::dataflow::lattice::MapLattice::join`] compares **stored** keys, so
/// pinning first gives both paths the same one-hop spelling and the meet keeps
/// what both prove; pinning after would pin a rectangle the merge already emptied.
///
/// Degrades to a plain [`meet_all`] with fewer than two reached inputs or an empty
/// rectangle side. Sound: [`pin_pairs`] adds only entailed bounds.
pub fn meet_pinned<B: Borrow<Lifted<Dbc>>>(
    states: &[B],
    his: &[u32],
    los: &[u32],
    max_hops: u32,
) -> Lifted<Dbc> {
    let reached = states
        .iter()
        .filter(|&s| matches!(s.borrow(), Lifted::Facts(_)))
        .count();
    if reached <= 1 || his.is_empty() || los.is_empty() {
        return meet_all(states);
    }
    let pinned: Vec<Lifted<Dbc>> = states
        .iter()
        .map(|s: &B| match s.borrow() {
            Lifted::Facts(d) => {
                let mut d = d.clone();
                let mut graph = Graph::of(&d);
                pin_pairs_on(&mut d, &mut graph, his, los, max_hops);
                // The matching **lower** half, `κ0 − hi`: an access needs both, and the
                // join loses it for the same stored-versus-reachable reason.
                pin_pairs_on(&mut d, &mut graph, &[SENTINEL_KEY], his, max_hops);
                Lifted::Facts(d)
            }
            Lifted::Unreached => Lifted::Unreached,
        })
        .collect();
    meet_all(&pinned)
}

/// Widen two lifted states, then re-assert `pinned` — the widening a caller
/// needs when it injects separately-verified facts at the widening node.
///
/// A key-wise widen drops whatever the previous round lacked, and a co-inductive
/// assumption is absent from the round before it was injected, so the fact the
/// header exists to carry would be the first, permanent, casualty. Re-asserting it
/// keeps it.
///
/// Terminating: `pinned` states constant bounds that cannot drift, so every other
/// key still widens. Sound only if `pinned` is *discharged elsewhere*; this
/// re-asserts, it does not prove. Empty `pinned` is exactly [`Lattice::widen`].
pub fn widen_pinned(
    prev: &Lifted<Dbc>,
    cand: &Lifted<Dbc>,
    pinned: &[(DiffKey, MaxBound)],
) -> Lifted<Dbc> {
    let widened = prev.widen(cand);
    if pinned.is_empty() {
        return widened;
    }
    match widened {
        Lifted::Facts(mut d) => {
            tighten_all(&mut d, pinned);
            Lifted::Facts(d)
        }
        Lifted::Unreached => Lifted::Unreached,
    }
}

#[cfg(test)]
mod tests {
    use axle_interval::POS_INF;

    use super::*;
    use crate::relational::query_diff;

    fn edge(dbc: &mut Dbc, hi: u32, lo: u32, c: i128) {
        dbc.set(DiffKey::new(hi, lo), MaxBound { limit: c });
    }

    /// [`super::scale_bound`] over an `i64` target, which the tests below that do
    /// not vary the integer type read through. Shadows the glob import on purpose.
    fn scale_bound(
        dbc: &mut Dbc,
        target: u32,
        base: u32,
        k: i128,
        c: i128,
        max_hops: u32,
        ceiling_hops: u32,
    ) -> ScaleOutcome {
        let scaling = Scaling {
            target,
            base,
            k,
            c,
            kind: IntKind::I64,
        };
        super::scale_bound(dbc, scaling, max_hops, ceiling_hops)
    }

    #[test]
    fn test_scale_bound_refuses_a_target_that_is_its_base_and_stores_nothing() {
        // Reddens without the refusal: `i := 2·i + 1` stores `i − i ≤ −1`, a
        // negative self-edge that makes the store contradictory and proves every
        // bound afterwards.
        let mut d = bounded_base(1, 1000);
        let before = d.clone();
        assert_eq!(
            scale_bound(&mut d, 1, 1, 2, 1, 4, 12),
            ScaleOutcome::TargetIsOperand
        );
        assert_eq!(d, before);
    }

    #[test]
    fn test_scale_bound_checks_the_ceiling_against_the_target_type_not_i64() {
        // Reddens when the headroom is taken from `i64`: an `i32` `2·i + 1` with
        // `i ≤ 2^31 − 1` wraps negative while the transfer would store `l ≥ 1`.
        let mut d = bounded_base(1, i32::MAX as i128);
        let before = d.clone();
        let scaling = Scaling {
            target: 2,
            base: 1,
            k: 2,
            c: 1,
            kind: IntKind::I32,
        };
        assert!(matches!(
            super::scale_bound(&mut d, scaling, 4, 12),
            ScaleOutcome::MayOverflow { .. }
        ));
        assert_eq!(d, before);
        let wide = Scaling {
            kind: IntKind::I64,
            ..scaling
        };
        assert_eq!(
            super::scale_bound(&mut d, wide, 4, 12),
            ScaleOutcome::Applied
        );
    }

    #[test]
    fn test_tighten_all_keeps_the_tighter_bound_whatever_the_arrival_order() {
        // The bug the batch form exists to prevent: a plain `set` loop lets the
        // looser `mask <= cap` clobber the tighter `mask <= cap - 1` by arrival
        // order, silently weakening every downstream query. Both orders must land
        // on the tighter bound.
        let loose = (DiffKey::new(1, 2), MaxBound { limit: 0 });
        let tight = (DiffKey::new(1, 2), MaxBound { limit: -1 });
        for batch in [[loose, tight], [tight, loose]] {
            let mut d = Dbc::new();
            tighten_all(&mut d, &batch);
            assert_eq!(d.get(&DiffKey::new(1, 2)).limit, -1, "batch={batch:?}");
        }
    }

    #[test]
    fn test_tighten_all_never_loosens_an_existing_bound() {
        let mut d = Dbc::new();
        edge(&mut d, 1, 2, -5);
        tighten_all(&mut d, &[(DiffKey::new(1, 2), MaxBound { limit: 100 })]);
        assert_eq!(
            d.get(&DiffKey::new(1, 2)).limit,
            -5,
            "a looser edge is ignored"
        );
        // …and an unrelated edge is still absorbed.
        tighten_all(&mut d, &[(DiffKey::new(3, 4), MaxBound { limit: 7 })]);
        assert_eq!(d.get(&DiffKey::new(3, 4)).limit, 7);
    }

    #[test]
    fn test_tighten_all_of_an_empty_batch_is_the_identity() {
        let mut d = Dbc::new();
        edge(&mut d, 1, 2, -1);
        let before = d.clone();
        tighten_all(&mut d, &[]);
        assert_eq!(d, before);
    }

    #[test]
    fn test_lower_edges_keeps_only_the_subtrahend_side() {
        // `key` = 5. `x − 5 ≤ c` (lower, survives an unknown upward move) is kept;
        // `5 − y ≤ c` (upper, `key` may have grown past `y`) is dropped, and so is
        // an edge naming neither.
        let mut d = Dbc::new();
        edge(&mut d, 1, 5, -2); // 1 − 5 ≤ −2   (lower)
        edge(&mut d, 2, 5, 0); //  2 − 5 ≤ 0    (lower)
        edge(&mut d, 5, 3, -1); // 5 − 3 ≤ −1   (upper — must be dropped)
        edge(&mut d, 7, 8, 4); //  unrelated
        let kept = lower_edges(&d, 5);
        assert_eq!(kept.len(), 2, "only the two lower edges: {kept:?}");
        assert!(kept.iter().all(|(k, _)| k.lo == 5));
        assert!(kept.contains(&(DiffKey::new(1, 5), MaxBound { limit: -2 })));
        assert!(kept.contains(&(DiffKey::new(2, 5), MaxBound { limit: 0 })));
    }

    #[test]
    fn test_lower_edges_skips_a_self_edge_and_an_absent_key() {
        let mut d = Dbc::new();
        edge(&mut d, 5, 5, -1); // a self-edge is neither a lower nor an upper edge
        assert!(lower_edges(&d, 5).is_empty());
        assert!(
            lower_edges(&d, 42).is_empty(),
            "an unknown key has no edges"
        );
    }

    /// `base ≥ 0` and `base ≤ ceiling`, the two premises `scale_bound` needs.
    /// `ceiling` is stated against κ0, which is where the transfer looks for it.
    fn bounded_base(base: u32, ceiling: i128) -> Dbc {
        let mut d = Dbc::new();
        edge(&mut d, 0, base, 0); // κ0 − base ≤ 0   (base ≥ 0)
        edge(&mut d, base, 0, ceiling); // base − κ0 ≤ ceiling
        d
    }

    #[test]
    fn test_scale_bound_orders_the_target_above_its_base_and_offset() {
        // `l = 2*i + 1` over a bounded, non-negative `i`: the two facts a bounds
        // proof is short of are `l ≥ i + 1` and `l ≥ 1`.
        let mut d = bounded_base(1, 1000);
        assert_eq!(
            scale_bound(&mut d, 2, 1, 2, 1, 4, 12),
            ScaleOutcome::Applied
        );
        assert_eq!(query_diff(&d, 1, 2, 4), -1, "l ≥ i + 1");
        assert_eq!(query_diff(&d, 0, 2, 4), -1, "l ≥ 1");
    }

    #[test]
    fn test_scale_bound_refuses_a_zero_multiplier_by_value_not_by_assertion() {
        // `k == 0` divides the headroom computation. A `debug_assert` is
        // compiled out of the release build, which is precisely the build where
        // the division would run — so the refusal must be observable in the
        // RETURN VALUE, which is what this asserts. A test that only checked
        // "does not panic" would pass in debug for the wrong reason.
        let mut d = bounded_base(1, 1000);
        let before = d.clone();
        assert_eq!(
            scale_bound(&mut d, 2, 1, 0, 1, 4, 12),
            ScaleOutcome::InvalidScaling { k: 0, c: 1 }
        );
        assert_eq!(d, before, "a refused scaling stores nothing");
    }

    #[test]
    fn test_scale_bound_refuses_an_inverting_multiplier_or_a_negative_offset() {
        // Below `k = 1` the scaling shrinks the base and both edges are false;
        // a negative `c` breaks `target ≥ c ≥ 0`. Neither may be admitted.
        for (k, c) in [(-2i128, 1i128), (0, 0), (2, -1)] {
            let mut d = bounded_base(1, 1000);
            let before = d.clone();
            assert_eq!(
                scale_bound(&mut d, 2, 1, k, c, 4, 12),
                ScaleOutcome::InvalidScaling { k, c }
            );
            assert_eq!(d, before, "k={k} c={c} stored something");
        }
    }

    #[test]
    fn test_scale_bound_refuses_a_base_that_may_be_negative() {
        // Without `base ≥ 0` the scaling runs the other way (`2 * -5 ≤ -5`), so
        // both edges would be false. Nothing may be stored.
        let mut d = Dbc::new();
        edge(&mut d, 1, 0, 1000); // a ceiling, but no floor
        assert_eq!(
            scale_bound(&mut d, 2, 1, 2, 1, 4, 12),
            ScaleOutcome::BaseMayBeNegative
        );
        assert_eq!(query_diff(&d, 0, 2, 4), POS_INF, "nothing invented");
    }

    #[test]
    fn test_scale_bound_refuses_a_base_with_no_ceiling_at_all() {
        // THE soundness property. A non-negative but unbounded base can be large
        // enough that `base * k` wraps — to a *negative*, the exact opposite of
        // what this transfer asserts, and nothing downstream can catch it: the
        // wrapped value satisfies any `target < len` it is later paired with.
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, 0); // base ≥ 0, and nothing more
        assert!(matches!(
            scale_bound(&mut d, 2, 1, 2, 1, 4, 12),
            ScaleOutcome::MayOverflow { ceiling, .. } if ceiling == POS_INF
        ));
        assert_eq!(query_diff(&d, 0, 2, 4), POS_INF, "nothing invented");
    }

    #[test]
    fn test_scale_bound_refuses_a_ceiling_too_high_for_the_multiplier() {
        // A ceiling is not enough on its own — it must leave room for the
        // multiply. The same base is accepted at `k = 2` and refused at a `k`
        // that would carry it past `i64::MAX`.
        let ceiling = i64::MAX as i128 / 3;
        let mut ok = bounded_base(1, ceiling);
        assert_eq!(
            scale_bound(&mut ok, 2, 1, 2, 0, 4, 12),
            ScaleOutcome::Applied
        );
        let mut too_big = bounded_base(1, ceiling);
        assert!(matches!(
            scale_bound(&mut too_big, 2, 1, 4, 0, 4, 12),
            ScaleOutcome::MayOverflow { .. }
        ));
        assert_eq!(query_diff(&too_big, 0, 2, 4), POS_INF, "nothing invented");
    }

    #[test]
    fn test_scale_bound_reaches_a_ceiling_only_the_deeper_budget_can_see() {
        // The ceiling premise chains out to κ0 — through the length term, the
        // container size, and so on — where a bounds query stops at its
        // neighbour. That is why the budget is a separate argument: at the
        // ordinary depth the same state refuses.
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, 0); // base ≥ 0
        for (hi, lo) in [(1, 2), (2, 3), (3, 4), (4, 5), (5, 0)] {
            edge(&mut d, hi, lo, 0); // base ≤ … ≤ κ0, five hops out
        }
        assert!(matches!(
            scale_bound(&mut d.clone(), 9, 1, 2, 1, 4, 4),
            ScaleOutcome::MayOverflow { .. }
        ));
        assert_eq!(
            scale_bound(&mut d, 9, 1, 2, 1, 4, 12),
            ScaleOutcome::Applied
        );
    }

    #[test]
    fn test_pin_pairs_makes_a_transitive_bound_survive_a_syntactic_merge() {
        // THE property. Path A proves `i ≤ len` directly; path B proves it only
        // via `i ≤ n ≤ len`. The sparse join compares stored keys, so without
        // pinning the two spellings share nothing and the merge drops the fact —
        // exactly the loop-header loss this primitive exists to prevent.
        let (i, n, len) = (1u32, 2, 3);
        let mut direct = Dbc::new();
        edge(&mut direct, i, len, -1);
        let mut transitive = Dbc::new();
        edge(&mut transitive, i, n, -1);
        edge(&mut transitive, n, len, 0);

        let naive = direct.join(&transitive);
        assert_eq!(
            query_diff(&naive, i, len, 4),
            POS_INF,
            "without pinning, the syntactic merge loses the relation"
        );

        let (his, los) = ([i], [len]);
        let mut a = direct.clone();
        let mut b = transitive.clone();
        pin_pairs(&mut a, &his, &los, 4);
        pin_pairs(&mut b, &his, &los, 4);
        assert_eq!(
            query_diff(&a.join(&b), i, len, 4),
            -1,
            "pinned first, the relation survives the merge"
        );
    }

    #[test]
    fn test_pin_pairs_stores_a_transitive_bound_as_one_hop() {
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, -1);
        edge(&mut d, 1, 2, 0);
        assert_eq!(
            query_diff(&d, 0, 2, 1),
            POS_INF,
            "2 hops, not reachable in 1"
        );
        pin_pairs(&mut d, &[0], &[2], 4);
        assert_eq!(query_diff(&d, 0, 2, 1), -1, "now a direct edge");
    }

    #[test]
    fn test_pin_pairs_only_pins_a_proven_non_positive_bound() {
        // An unproven pair must stay absent (nothing invented), and a *positive*
        // provable bound is deliberately not pinned — the rectangle exists to
        // carry `hi ≤ lo` relations, and pinning `hi ≤ lo + 5` would grow the
        // stored edge set for no elision.
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, 5); // provable, but positive
        pin_pairs(&mut d, &[0, 9], &[1], 4);
        assert_eq!(
            d.get(&DiffKey::new(0, 1)).limit,
            5,
            "left at its original value"
        );
        assert_eq!(
            d.get(&DiffKey::new(9, 1)).limit,
            POS_INF,
            "an unproven pair is never invented"
        );
    }

    #[test]
    fn test_pin_pairs_changes_no_uncapped_query_answer() {
        // Soundness: pinning materialises facts the graph already entails, so with
        // an uncapped hop budget every pairwise answer is unchanged — it can
        // neither invent a tighter bound nor loosen an existing one.
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, -1);
        edge(&mut d, 1, 2, 0);
        edge(&mut d, 2, 3, -1);
        edge(&mut d, 3, 0, 4);
        let keys = [0u32, 1, 2, 3];
        let answers = |d: &Dbc| -> Vec<i128> {
            keys.iter()
                .flat_map(|&hi| keys.iter().map(move |&lo| (hi, lo)))
                .map(|(hi, lo)| query_diff(d, hi, lo, 16))
                .collect()
        };
        let before = answers(&d);
        pin_pairs(&mut d, &keys, &keys, 16);
        assert_eq!(before, answers(&d), "pinning preserves every query answer");
    }

    #[test]
    fn test_pin_pairs_of_an_empty_rectangle_is_the_identity() {
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, -1);
        let before = d.clone();
        pin_pairs(&mut d, &[], &[1], 4);
        pin_pairs(&mut d, &[0], &[], 4);
        assert_eq!(d, before);
    }

    #[test]
    fn test_meet_pinned_keeps_a_relation_the_bare_meet_would_drop() {
        // THE property, at the merge rather than at one state: path A proves
        // `i <= len` directly, path B only via `i <= n <= len`. Pinning inside
        // the meet is what makes the two spellings agree.
        let (i, n, len) = (1u32, 2, 3);
        let mut direct = Dbc::new();
        edge(&mut direct, i, len, -1);
        let mut transitive = Dbc::new();
        edge(&mut transitive, i, n, -1);
        edge(&mut transitive, n, len, 0);
        let states = [Lifted::Facts(direct), Lifted::Facts(transitive)];

        let Lifted::Facts(bare) = meet_all(&states) else {
            panic!("both inputs are reached")
        };
        assert_eq!(
            query_diff(&bare, i, len, 4),
            POS_INF,
            "the bare meet loses it"
        );

        let Lifted::Facts(pinned) = meet_pinned(&states, &[i], &[len], 4) else {
            panic!("both inputs are reached")
        };
        assert_eq!(
            query_diff(&pinned, i, len, 4),
            -1,
            "pinning in the meet keeps it"
        );
    }

    #[test]
    fn test_meet_pinned_degrades_to_the_bare_meet_when_it_cannot_help() {
        // Fewer than two reached inputs, or an empty side of the rectangle: no
        // merge can lose anything, so the pinning must not be paid for.
        let mut d = Dbc::new();
        edge(&mut d, 1, 2, -1);
        edge(&mut d, 2, 3, 0);
        let one = [Lifted::Facts(d.clone()), Lifted::Unreached];
        assert_eq!(meet_pinned(&one, &[1], &[3], 4), meet_all(&one));

        let two = [Lifted::Facts(d.clone()), Lifted::Facts(d)];
        assert_eq!(meet_pinned(&two, &[], &[3], 4), meet_all(&two));
        assert_eq!(meet_pinned(&two, &[1], &[], 4), meet_all(&two));
        assert_eq!(
            meet_pinned::<Lifted<Dbc>>(&[], &[1], &[3], 4),
            Lifted::Unreached
        );
    }

    #[test]
    fn test_widen_pinned_re_asserts_an_edge_the_plain_widen_would_discard() {
        // The bug this exists to prevent: a key-wise widen drops whatever is
        // absent from the previous round, and an assumption is by construction
        // absent from the round before it was injected — so the very fact the
        // header carries would be the first casualty, permanently.
        let prev: Lifted<Dbc> = Lifted::Facts(Dbc::new());
        let mut cand_d = Dbc::new();
        edge(&mut cand_d, 1, 2, 0);
        let cand = Lifted::Facts(cand_d);

        let Lifted::Facts(plain) = prev.widen(&cand) else {
            panic!("reached")
        };
        assert_eq!(
            plain.get(&DiffKey::new(1, 2)).limit,
            POS_INF,
            "the plain widen discards it"
        );

        let assumed = [(DiffKey::new(1, 2), MaxBound { limit: 0 })];
        let Lifted::Facts(kept) = widen_pinned(&prev, &cand, &assumed) else {
            panic!("reached")
        };
        assert_eq!(
            kept.get(&DiffKey::new(1, 2)).limit,
            0,
            "re-asserted after widening"
        );
    }

    #[test]
    fn test_widen_pinned_with_nothing_pinned_is_the_plain_widen() {
        let mut a = Dbc::new();
        edge(&mut a, 1, 2, -5);
        let mut b = Dbc::new();
        edge(&mut b, 1, 2, 0);
        let (prev, cand) = (Lifted::Facts(a), Lifted::Facts(b));
        assert_eq!(widen_pinned(&prev, &cand, &[]), prev.widen(&cand));
        // An unreached state stays unreached whatever is pinned.
        assert_eq!(
            widen_pinned(
                &Lifted::Unreached,
                &Lifted::Unreached,
                &[(DiffKey::new(1, 2), MaxBound { limit: 0 })]
            ),
            Lifted::Unreached
        );
    }

    #[test]
    fn test_tighten_reports_narrowing_only_for_a_strictly_tighter_bound() {
        // A repeated proof is not new information, so re-asserting the same bound
        // must report no change.
        let mut d = Dbc::new();
        assert!(tighten(&mut d, DiffKey::new(1, 2), 4));
        assert!(!tighten(&mut d, DiffKey::new(1, 2), 4));
        assert!(tighten(&mut d, DiffKey::new(1, 2), 3));
        assert_eq!(d.get(&DiffKey::new(1, 2)).limit, 3);
    }

    #[test]
    fn test_tighten_to_top_stores_nothing_and_reports_no_change() {
        // ⊤ is the absent default: storing it would break the canonical form.
        let mut d = Dbc::new();
        assert!(!tighten(&mut d, DiffKey::new(1, 2), POS_INF));
        assert!(d.is_empty());
    }

    #[test]
    fn test_forget_keys_removes_an_edge_naming_either_endpoint() {
        // Edges touching key 0 on either side and key 4 must go; an edge between
        // two surviving keys stays.
        let mut d = Dbc::new();
        edge(&mut d, 1, 0, -1);
        edge(&mut d, 0, 2, -1);
        edge(&mut d, 3, 4, -1);
        edge(&mut d, 5, 6, -2);
        forget_keys(&mut d, &[0, 4]);
        assert_eq!(d.len(), 1);
        assert_eq!(d.get(&DiffKey::new(5, 6)).limit, -2);
    }

    #[test]
    fn test_forget_keys_of_an_absent_key_changes_nothing() {
        let mut d = Dbc::new();
        edge(&mut d, 1, 0, -1);
        let before = d.clone();
        forget_keys(&mut d, &[99]);
        assert_eq!(d, before);
    }

    #[test]
    fn test_eliminate_key_with_no_outgoing_edge_only_forgets_it() {
        // Key 1 is only ever a minuend, so no path runs through it: elimination
        // composes nothing and removes its one edge.
        let mut d = Dbc::new();
        edge(&mut d, 1, 0, -1);
        eliminate_key(&mut d, 1);
        assert!(d.is_empty());
    }

    #[test]
    fn test_eliminate_key_never_plants_a_self_edge() {
        // The loop 0 → 1 → 0 composes to `0 − 0`, which is a tautology or a
        // contradiction, never a relation between two keys.
        let mut d = Dbc::new();
        edge(&mut d, 1, 0, 3);
        edge(&mut d, 0, 1, -1);
        eliminate_key(&mut d, 1);
        assert!(d.is_empty());
    }

    #[test]
    fn test_eliminate_key_saturates_a_composed_bound_instead_of_wrapping() {
        // `MAX − 1 + 5` leaves the bound range and must read as no constraint. A
        // wrapping add would store a large negative bound between the outer keys.
        let mut d = Dbc::new();
        edge(&mut d, 1, 0, POS_INF - 1);
        edge(&mut d, 2, 1, 5);
        eliminate_key(&mut d, 1);
        assert_eq!(d.get(&DiffKey::new(2, 0)).limit, POS_INF);
        assert!(d.is_empty());
    }

    #[test]
    fn test_shifted_edges_applies_the_delta_on_the_side_the_key_sits() {
        // As subtrahend the key's bound moves down by the delta; as minuend it moves up.
        let mut d = Dbc::new();
        edge(&mut d, 1, 0, 4);
        assert_eq!(
            shifted_edges(&d, 0, 3),
            vec![(DiffKey::new(1, 0), MaxBound { limit: 1 })]
        );
        assert_eq!(
            shifted_edges(&d, 1, 3),
            vec![(DiffKey::new(1, 0), MaxBound { limit: 7 })]
        );
    }

    #[test]
    fn test_scale_bound_accepts_a_ceiling_exactly_at_the_headroom() {
        // Headroom for `2·base + 1` is `(i64::MAX − 1) / 2 = 2^62 − 1`: a ceiling on
        // that value keeps the product in range, one past it does not.
        let mut at_headroom = bounded_base(1, (1i128 << 62) - 1);
        assert_eq!(
            scale_bound(&mut at_headroom, 2, 1, 2, 1, 4, 12),
            ScaleOutcome::Applied
        );
        let mut past_headroom = bounded_base(1, 1i128 << 62);
        assert_eq!(
            scale_bound(&mut past_headroom, 2, 1, 2, 1, 4, 12),
            ScaleOutcome::MayOverflow {
                ceiling: 1i128 << 62,
                headroom: (1i128 << 62) - 1,
            }
        );
    }

    #[test]
    fn test_scale_bound_accepts_a_unit_multiplier_at_the_boundary() {
        // `k = 1` is a plain copy, the smallest multiplier the transfer admits.
        let mut d = bounded_base(1, 1000);
        assert_eq!(
            scale_bound(&mut d, 2, 1, 1, 0, 4, 12),
            ScaleOutcome::Applied
        );
        assert_eq!(d.get(&DiffKey::new(SENTINEL_KEY, 2)).limit, 0);
    }

    #[test]
    fn test_scale_bound_keeps_a_tighter_existing_target_bound() {
        // The target is already known to be at least 10, so the transfer's looser
        // `target ≥ c` edge must not overwrite it.
        let mut d = bounded_base(1, 1000);
        edge(&mut d, SENTINEL_KEY, 2, -10);
        assert_eq!(
            scale_bound(&mut d, 2, 1, 2, 1, 4, 12),
            ScaleOutcome::Applied
        );
        assert_eq!(d.get(&DiffKey::new(SENTINEL_KEY, 2)).limit, -10);
    }

    #[test]
    fn test_eliminate_key_is_idempotent_once_the_key_is_gone() {
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, -1);
        edge(&mut d, 1, 2, 0);
        eliminate_key(&mut d, 1);
        let once = d.clone();
        eliminate_key(&mut d, 1);
        assert_eq!(d, once);
        assert_eq!(query_diff(&d, 0, 2, 4), -1);
    }

    #[test]
    fn test_shifted_edges_keeps_a_bottom_edge_absorbing_through_a_shift() {
        // `hi − lo ≤ −∞` is unsatisfiable, and a finite shift must not make it
        // satisfiable: the shifted edge has to stay at ⊥.
        use axle_interval::NEG_INF;
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, NEG_INF);
        assert_eq!(
            shifted_edges(&d, 0, 1),
            vec![(DiffKey::new(0, 1), MaxBound { limit: NEG_INF })]
        );
    }

    /// The edges a grid of stores is drawn from: a cycle, a chain off it, an
    /// edge on the sentinel and one naming a key nothing else does.
    const GRID_EDGES: [(u32, u32, i128); 6] = [
        (1, 0, 3),
        (2, 1, -1),
        (0, 2, 4),
        (3, 2, 0),
        (4, 3, -2),
        (6, 5, 7),
    ];

    /// Every store holding a subset of [`GRID_EDGES`].
    fn grid_stores() -> Vec<Dbc> {
        (0u32..1 << GRID_EDGES.len()).map(grid_store).collect()
    }

    /// The store holding the edges of [`GRID_EDGES`] whose bit is set in
    /// `subset`.
    fn grid_store(subset: u32) -> Dbc {
        let mut store = Dbc::new();
        let chosen = GRID_EDGES
            .iter()
            .enumerate()
            .filter(|(at, _)| subset & (1 << at) != 0);
        for (_, &(hi, lo, c)) in chosen {
            edge(&mut store, hi, lo, c);
        }
        store
    }

    /// The transfer stated edge by edge: reset to ⊤ each edge naming a key.
    fn forgotten_edge_by_edge(d: &Dbc, keys: &[u32]) -> Dbc {
        let mut out = d.clone();
        for (dk, _) in d.iter() {
            if keys.contains(&dk.hi) || keys.contains(&dk.lo) {
                out.set(*dk, MaxBound { limit: POS_INF });
            }
        }
        out
    }

    #[test]
    fn test_forget_keys_matches_the_edge_by_edge_reset_on_every_grid_store() {
        let key_sets: [&[u32]; 6] = [&[0], &[2], &[5], &[0, 3], &[1, 2, 6], &[9]];
        for store in grid_stores() {
            for keys in key_sets {
                let mut forgotten = store.clone();
                forget_keys(&mut forgotten, keys);
                let expected = forgotten_edge_by_edge(&store, keys);
                assert_eq!(forgotten, expected, "keys {keys:?} of {store:?}");
            }
        }
    }

    #[test]
    fn test_forget_keys_leaves_no_edge_naming_a_forgotten_key() {
        for mut store in grid_stores() {
            forget_keys(&mut store, &[2, 3]);
            assert!(store
                .iter()
                .all(|(dk, _)| ![dk.hi, dk.lo].iter().any(|k| [2, 3].contains(k))));
        }
    }

    #[test]
    fn test_forget_keys_of_a_key_given_twice_is_the_same_forget() {
        for store in grid_stores() {
            let mut once = store.clone();
            let mut twice = store;
            forget_keys(&mut once, &[2]);
            forget_keys(&mut twice, &[2, 2]);
            assert_eq!(once, twice);
        }
    }

    /// [`pin_pairs`] with every `lo` walked, whether or not an edge leaves it.
    fn pinned_walking_every_lo(d: &Dbc, his: &[u32], los: &[u32], max_hops: u32) -> Dbc {
        let mut out = d.clone();
        for &lo in los {
            let row = relax_from(&out.clone(), lo, max_hops);
            for &hi in his {
                let q = row_bound(&row, hi);
                if hi != lo && q <= 0 {
                    tighten(&mut out, DiffKey::new(hi, lo), q);
                }
            }
        }
        out
    }

    #[test]
    fn test_pin_pairs_matches_a_walk_of_every_lo_on_every_grid_store() {
        // Keys 4 and 6 are only ever a minuend and 9 is in no store: the three
        // sources the skip is about.
        let his = [0u32, 1, 2, 3, 4];
        let los = [0u32, 2, 4, 6, 9];
        for store in grid_stores() {
            let mut pinned = store.clone();
            pin_pairs(&mut pinned, &his, &los, 4);
            assert_eq!(
                pinned,
                pinned_walking_every_lo(&store, &his, &los, 4),
                "{store:?}"
            );
        }
    }

    #[test]
    fn test_pin_pairs_from_a_lo_no_edge_leaves_pins_nothing() {
        let mut d = Dbc::new();
        edge(&mut d, 1, 0, -1);
        let before = d.clone();
        pin_pairs(&mut d, &[0], &[1], 4);
        assert_eq!(d, before, "key 1 is only a minuend: nothing is below it");
    }
}
