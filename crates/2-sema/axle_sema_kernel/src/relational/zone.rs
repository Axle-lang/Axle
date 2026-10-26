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

use crate::dataflow::lattice::{Lattice, Lifted};
use crate::dataflow::meet_all;
use crate::interval::POS_INF;
use crate::relational::{relax_from, row_bound, Dbc, DiffKey, Graph, MaxBound, SENTINEL_KEY};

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

/// [`tighten`] over a batch of edges. A plain `Dbc::set` loop lets two edges over
/// the **same** [`DiffKey`] clobber each other by arrival order (a looser
/// `mask ≤ cap` overwriting `mask ≤ cap − 1`); folding through `tighten` takes the
/// minimum, the only correct reading of "these are all proven".
pub fn tighten_all(dbc: &mut Dbc, edges: &[(DiffKey, MaxBound)]) {
    for &(dk, mb) in edges {
        tighten(dbc, dk, mb.limit);
    }
}

/// Forget every key in `keys`: reset each edge naming one to ⊤ ([`POS_INF`]), the
/// canonical-absent bound. The standard zone transfer for a reassigned variable;
/// it only **loosens**, so it is always sound.
pub fn forget_keys(dbc: &mut Dbc, keys: &[u32]) {
    if keys.is_empty() {
        return;
    }
    let doomed: Vec<DiffKey> = dbc
        .iter()
        .filter(|(k, _)| keys.contains(&k.hi) || keys.contains(&k.lo))
        .map(|(k, _)| *k)
        .collect();
    for k in doomed {
        dbc.set(k, MaxBound { limit: POS_INF });
    }
}

/// Existentially eliminate `key`, preserving every implied constraint that does
/// **not** mention it: each incoming edge `x →(a) key` composes with each outgoing
/// `key →(b) y` into `x →(a+b) y` (saturating), the single-variable
/// Fourier–Motzkin step, then [`forget_keys`] removes `key`.
///
/// Unlike [`forget_keys`], which loses every bound routed through `key`, this is
/// exact for one variable in a system without a negative cycle
/// (`query_diff(a, b, ·)` is unchanged for surviving `a, b`) and only adds **true**
/// bounds. Its use is a rebind `key := other`: `parent ≤ key ≤ len` becomes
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
                tighten(dbc, DiffKey::new(y, x), a.saturating_add(b));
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
                    limit: mb.limit.saturating_add(delta),
                },
            ));
        } else if dk.lo == key && dk.hi != key {
            out.push((
                *dk,
                MaxBound {
                    limit: mb.limit.saturating_sub(delta),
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

/// The premises [`scale_bound`] discharged, or the one that refused it; traced,
/// since a silent refusal and an unrecognised scaling look alike from the state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScaleOutcome {
    /// Both premises held; the bounds are now stored.
    Applied,
    /// `base` is not provably `≥ 0`, so the scaling may run the other way.
    BaseMayBeNegative,
    /// `base` has no proven ceiling low enough to keep `base · k + c` inside
    /// [`i64`]. Carries the ceiling found (`POS_INF` when there is none) and the
    /// largest one that would have been accepted.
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
    target: u32,
    base: u32,
    k: i128,
    c: i128,
    max_hops: u32,
    ceiling_hops: u32,
) -> ScaleOutcome {
    // Decided before anything is read or written: the premises and the headroom divisor.
    if k < 1 || c < 0 {
        return ScaleOutcome::InvalidScaling { k, c };
    }
    // `base ≥ 0`  ⟺  `κ0 − base ≤ 0`.
    if row_bound(&relax_from(dbc, base, max_hops), SENTINEL_KEY) > 0 {
        return ScaleOutcome::BaseMayBeNegative;
    }
    let headroom = (i64::MAX as i128 - c) / k;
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
/// The merge is *syntactic* ([`crate::MapLattice::join`] compares stored keys). A
/// relation held directly on one path and transitively on another (via κ0, a
/// counter chain, a bridging term) has two spellings, so the join drops it though
/// both paths prove it. Pinning it as a one-hop edge on each incoming state
/// *before* the merge makes the join see it; this carries a loop-carried
/// `idx < len` across a header.
///
/// # Cost
/// One [`relax_from`] per `lo`: `O(|los| · max_hops · E)`, confined to the chosen
/// rectangle, so a function with no index/bound pair pays nothing.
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
/// The order matters: [`crate::MapLattice::join`] compares **stored** keys, so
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
    use super::*;
    use crate::relational::query_diff;

    fn edge(dbc: &mut Dbc, hi: u32, lo: u32, c: i128) {
        dbc.set(DiffKey::new(hi, lo), MaxBound { limit: c });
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
}
