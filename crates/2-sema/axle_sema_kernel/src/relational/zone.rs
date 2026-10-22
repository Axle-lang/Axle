//! The zone transfers — how a [`Dbc`] *changes* as an analysis walks a program,
//! as opposed to [the domain itself](super) (the edges, and the query that
//! composes them).
//!
//! Every operation here is stated once, in key-opaque form, so `axle_sema`
//! sequences them rather than re-deriving the graph algebra at each call site
//! (L0, R-09). They fall into three groups:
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
//! [`pin_pairs`] sits slightly apart: it materialises transitively-provable
//! bounds as **stored** edges, so they survive the sparse domain's *syntactic*
//! merge. That is a precision operation, not a semantic one — it changes what a
//! capped query can reach, never what the state means.
//!
//! [`scale_bound`] is the one transfer that can *fail*: an affine scaling
//! `target := base · k + c` is order-preserving only over a range of `base`, so
//! it discharges its own premises against the state and reports whether it
//! applied.
//!
//! **Soundness direction, once, for all of them.** A must-analysis reading this
//! domain elides a check only on a proven bound, so *loosening* is always safe
//! and *tightening* is what must be justified. `forget_keys` / `lower_edges`
//! only loosen. `tighten` / `tighten_all` narrow only toward a bound the caller
//! proved. `eliminate_key` / `pin_pairs` add only bounds the graph already
//! entails. None of them can invent a bound the seeds do not support.

use std::borrow::Borrow;

use crate::dataflow::lattice::{Lattice, Lifted};
use crate::dataflow::meet_all;
use crate::interval::POS_INF;
use crate::relational::{relax_from, row_bound, Dbc, DiffKey, Graph, MaxBound, SENTINEL_KEY};

/// Narrow the bound on `dk` toward `c`, keeping the **tighter** (smaller) of the
/// current and new bound — the domain's single-edge meet. Every seed / assumed
/// guard / re-injected summary adds a proven difference through this, so a looser
/// bound can never clobber a tighter one already established.
///
/// Answers whether the bound narrowed.
pub fn tighten(dbc: &mut Dbc, dk: DiffKey, c: i128) -> bool {
    let narrows = c < dbc.get(&dk).limit;
    if narrows {
        dbc.set(dk, MaxBound { limit: c });
    }
    narrows
}

/// [`tighten`] over a batch of edges — absorb a whole seed / invariant /
/// re-injection set in one call, each edge keeping the tighter of its current
/// and new bound.
///
/// The batch form exists because the per-edge alternative invites a real bug: a
/// plain `Dbc::set` loop lets two edges over the **same** [`DiffKey`] clobber one
/// another by arrival order, so a looser `mask ≤ cap` can silently overwrite a
/// tighter `mask ≤ cap − 1` and weaken every downstream query. Folding through
/// `tighten` makes the result order-independent — the minimum over the batch —
/// which is the only correct reading of "these are all proven".
pub fn tighten_all(dbc: &mut Dbc, edges: &[(DiffKey, MaxBound)]) {
    for &(dk, mb) in edges {
        tighten(dbc, dk, mb.limit);
    }
}

/// Project out (forget) every key in `keys`: drop each edge naming one as either
/// endpoint by resetting it to ⊤ ([`POS_INF`]), the canonical-absent bound. The
/// standard zone "forget variables" transfer — a reassigned / killed variable's
/// old relations no longer hold. Forgetting only ever **loosens**: no surviving
/// query can tighten, so it is always sound.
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

/// Existentially project out (eliminate) `key`, preserving every implied
/// difference constraint that does **not** mention `key`. Before dropping it,
/// compose each incoming edge `x →(a) key` with each outgoing edge
/// `key →(b) y` into the direct edge `x →(a+b) y` (saturating) — the
/// single-variable Fourier–Motzkin / zone "project one clock" step — so a bound
/// that held only *transitively through* `key` survives as an explicit edge.
/// Then [`forget_keys`] removes `key`.
///
/// Contrast [`forget_keys`], which merely drops `key`'s edges and thereby loses
/// every transitive bound routed through it. Elimination is exact for one
/// variable in a system without a negative cycle: `query_diff(a, b, ·)` is
/// unchanged for every surviving `a, b`. It only ever adds a **true** composed
/// bound, so a must-analysis reading the result stays sound. The motivating use
/// is a rebind `key := other`: the old value's transitive relations
/// (`parent ≤ key ≤ len`) are materialised as direct edges (`parent ≤ len`)
/// before the write kills `key`, so the sparse per-edge merge downstream can
/// still keep them.
pub fn eliminate_key(dbc: &mut Dbc, key: u32) {
    // Snapshot before mutating: edges into `key` (`key − x ≤ a`, the path edge
    // `x →(a) key`) and out of `key` (`y − key ≤ b`, the edge `key →(b) y`),
    // excluding any self-edge on `key`.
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
            // `x →(a) key →(b) y`  ⟹  `y − x ≤ a + b`. A trivial `x == y` cycle
            // proves nothing new and could plant a spurious self-edge — skip it.
            if x != y {
                tighten(dbc, DiffKey::new(y, x), a.saturating_add(b));
            }
        }
    }
    forget_keys(dbc, &[key]);
}

/// The edges a self-referential assignment `key := key + delta` produces, read
/// from the current (pre-update) state and returned for the caller to re-assert
/// **after** forgetting `key`: the update kills `key`'s old relations, then these
/// reinstate them shifted. An edge `key − Y ≤ b` becomes `key − Y ≤ b + delta`; a
/// `Y − key ≤ b` becomes `Y − key ≤ b − delta` (saturating). The textbook zone
/// `x := x + c` transfer, generic over keys.
///
/// The sum is taken in unbounded integers: exact for a quantity that cannot
/// wrap (a container's logical size), **false for a fixed-width variable**,
/// whose step goes through [`super::shifted_wrapping_edges`] instead.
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

/// The edges naming `key` as the **subtrahend** — every `x − key ≤ c` — read from
/// the current state for the caller to re-assert after a kill.
///
/// This is the half of `key`'s relations that survives a change known only to
/// move `key` **upward** by an unknown amount. `x ≤ key_old` and
/// `key_new ≥ key_old` give `x ≤ key_new`, so a lower edge stays true; an *upper*
/// edge `key − y ≤ c` does not (`key` may have grown past `y`) and is
/// deliberately not returned. The motivating use is a call whose effect on a
/// tracked quantity is "monotone but unquantified": forget the key wholesale,
/// then re-assert exactly these.
///
/// Sound because it only ever re-asserts a subset of what already held: dropping
/// the upper edges loosens, and keeping the lower ones is justified by the
/// caller's monotonicity claim — which is the caller's to establish.
pub fn lower_edges(dbc: &Dbc, key: u32) -> Vec<(DiffKey, MaxBound)> {
    dbc.iter()
        .filter(|(k, _)| k.lo == key && k.hi != key)
        .map(|(&k, &v)| (k, v))
        .collect()
}

/// The premises [`scale_bound`] discharged, or the one that refused it — the
/// answer a caller traces, since a silent refusal and a scaling that was never
/// recognised look identical from the state alone.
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
/// The obvious upper companion (`target ≤ base · k + c`) is **not** a difference
/// bound — it needs the product itself — so only the lower half is expressible
/// here, and that is the half a bounds proof is short of.
///
/// # Both premises are checked against `dbc`, and neither is optional
///
/// * **`base ≥ 0`.** For a negative base the scaling reverses (`base · k ≤ base`)
///   and every edge below is false.
/// * **`base · k + c` does not overflow.** Multiplication wraps, and it wraps to
///   a *negative* — precisely the opposite of what this asserts. Nothing
///   downstream can catch that: a wrapped `target` satisfies any `target < len`
///   upper bound it is later paired with, because it is hugely negative. So the
///   state must prove a **constant** ceiling on `base` small enough that the
///   result stays in range, and `ceiling_hops` is given separately because that
///   chain runs out to κ0 rather than stopping at a neighbouring term.
///
/// Either premise unproven ⟹ nothing is stored and the caller keeps whatever
/// check it was hoping to drop.
///
/// # Soundness
/// Both stored edges are entailed by the premises alone (`k ≥ 1 ∧ c ≥ 0 ∧
/// base ≥ 0 ∧ no overflow ⟹ base · k + c ≥ base + c ≥ c ≥ 0`), so like every
/// other transfer here this adds only bounds the state already supports.
///
/// # Refusal on a range this proves nothing about
/// `k < 1` or `c < 0` yields [`ScaleOutcome::InvalidScaling`] and stores
/// nothing: outside that range the relation inverts, and admitting it would make
/// the domain state a falsehood. The check is a *value*, not an assertion —
/// `k == 0` also divides the headroom computation below, and a `debug_assert`
/// is compiled out of exactly the build where that division would run.
pub fn scale_bound(
    dbc: &mut Dbc,
    target: u32,
    base: u32,
    k: i128,
    c: i128,
    max_hops: u32,
    ceiling_hops: u32,
) -> ScaleOutcome {
    // The premises the two stored edges are entailed by, and the divisor of the
    // headroom below: both are decided here, before anything is read or written.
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
/// transitively for `hi ∈ his`, `lo ∈ los` — a targeted closure of one
/// rectangle of the difference matrix.
///
/// # Why a stored edge is not the same as a provable one
/// The domain is sparse and its merge is *syntactic*: [`crate::MapLattice::join`]
/// compares stored keys. A relation held **directly** on one path and only
/// **transitively** on another (routed through κ0, a counter chain, a bridging
/// term) has two different spellings, so the join finds no common key and drops
/// it — even though both paths genuinely prove it. Pinning the relation as an
/// explicit one-hop edge on each incoming state *before* the merge makes the
/// join see it. This is what carries a loop-carried `idx < len` across a header.
///
/// # Cost
/// One [`relax_from`] per `lo`, not one per pair: `O(|los| · max_hops · E)`
/// rather than `O(|his| · |los| · max_hops · E)`. Confined to the caller's chosen
/// rectangle, so a function with no index/bound pair pays nothing.
///
/// # Soundness
/// Only a **proven** bound is pinned (`q ≤ 0`); an unproven pair stays absent.
/// Every pinned edge is a [`relax_from`] answer, itself a sound upper bound, so
/// this only ever makes explicit what the seeds already entail. Contrast
/// [`super::close_over`], which pins *every* bound among a key set at its exact
/// value; `pin_pairs` is the cheap directed form for the one rectangle that
/// matters.
pub fn pin_pairs(dbc: &mut Dbc, his: &[u32], los: &[u32], max_hops: u32) {
    if his.is_empty() || los.is_empty() {
        return;
    }
    let mut graph = Graph::of(dbc);
    pin_pairs_on(dbc, &mut graph, his, los, max_hops);
}

/// [`pin_pairs`] over a graph already laid out for `dbc`, which it keeps in
/// step with every edge it pins — so a caller pinning several rectangles in a
/// row lays the graph out once.
fn pin_pairs_on(dbc: &mut Dbc, graph: &mut Graph, his: &[u32], los: &[u32], max_hops: u32) {
    // Each row reads the store as the rows before it left it, so every
    // tightening is mirrored into the graph the next row walks.
    for &lo in los {
        // One relaxation yields `hi − lo` for every `hi` at once.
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
/// The order is the whole point. [`crate::MapLattice::join`] compares **stored**
/// keys, so a relation held directly on one path and only transitively on
/// another has two spellings and the merge drops it. Pinning first gives both
/// paths the same one-hop spelling, so the meet keeps what both genuinely prove.
/// Meeting first and pinning after would pin a rectangle the merge has already
/// emptied.
///
/// Degrades to a plain [`meet_all`] when fewer than two inputs are reached or
/// either side of the rectangle is empty — a single-predecessor node and a
/// bound-free function pay nothing.
///
/// Sound: [`pin_pairs`] only materialises bounds the state already entails, so
/// this cannot make a merge keep a relation neither path proved.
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
                // The matching **lower** half, `κ0 − hi`. An access needs both
                // bounds and the join loses this one for the same reason: on one
                // path the fact is stored against a rebound name and reachable
                // only through the equality, on the other it is stored directly.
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
/// A key-wise widen compares against the previous round and drops whatever is
/// absent there. A co-inductive assumption is by construction absent from the
/// round before it was injected, so the very fact the header exists to carry
/// would be the first casualty — and permanently, since widening is never
/// undone. Re-asserting it afterwards is what keeps it.
///
/// Terminating: `pinned` states constant bounds, which cannot drift, so every
/// other key still widens normally and the ascending chain still stabilises.
/// Sound only insofar as `pinned` is *discharged elsewhere* — this re-asserts,
/// it does not prove. An empty `pinned` is exactly [`Lattice::widen`].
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
