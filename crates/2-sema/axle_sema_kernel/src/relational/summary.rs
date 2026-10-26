//! Interprocedural composition for the difference-bound domain — the generic
//! *summarize → instantiate → absorb* operations an assume-guarantee analysis
//! needs to carry a relation across a call boundary.
//!
//! Pure key algebra (L0, R-09): the kernel still never learns what a key means.
//! `axle_sema` picks which keys form a procedure's **interface** (its parameters
//! / receiver / return), [`summarize`]s the procedure's proven relations onto
//! them, [`rename`]s the formals to a call site's actuals, and [`tighten_into`]
//! the caller state — none of which requires the kernel to know a key is an
//! Axle `ContainerSize` or a loop index. The whole interprocedural mechanism is
//! three sound, deterministic operations on [`Dbc`], property-tested here against
//! the same brute-force oracle `query_diff` is.

use std::collections::BTreeMap;

use crate::interval::POS_INF;
use crate::relational::zone::tighten;
use crate::relational::{row_bound, Dbc, DiffKey, Graph, MaxBound};

/// Project `dbc` onto its `interface` keys: a fresh [`Dbc`] over **only** those
/// keys, carrying — for each ordered pair — the tightest bound transitively
/// provable in `dbc` within `max_hops`. Every internal key is eliminated, so the
/// result is a self-contained **procedure summary** over its interface.
///
/// Sound by construction: each emitted edge is a path the bounded relaxation
/// walked, so a query on the summary can only ever *raise* (weaken) the answer
/// versus the original — never invent a tighter one.
///
/// One relaxation per interface key over one shared [`Graph`], not one per
/// *pair*: the row from `lo` carries every `hi − lo` at once, so the projection
/// costs `O(|interface| · max_hops · E)` instead of
/// `O(|interface|² · max_hops · E)`. That factor is what makes [`close_over`]
/// affordable inside a per-node transfer.
pub fn summarize(dbc: &Dbc, interface: &[u32], max_hops: u32) -> Dbc {
    let mut out = Dbc::new();
    for (dk, c) in closure_edges(&Graph::of(dbc), interface, max_hops) {
        out.set(dk, MaxBound { limit: c });
    }
    out
}

/// Every finite `hi − lo` bound among `keys` the relaxation proves within
/// `max_hops`, one relaxation per `lo`.
fn closure_edges<'a>(
    graph: &'a Graph,
    keys: &'a [u32],
    max_hops: u32,
) -> impl Iterator<Item = (DiffKey, i128)> + 'a {
    keys.iter().flat_map(move |&lo| {
        let (row, _) = graph.relax(lo, max_hops);
        keys.iter()
            .filter(move |&&hi| hi != lo)
            .map(move |&hi| (DiffKey::new(hi, lo), row_bound(&row, hi)))
            .filter(|&(_, c)| c < POS_INF)
            .collect::<Vec<_>>()
    })
}

/// Rename every key of `dbc` through `map` (a formal → actual substitution),
/// keeping the **tightest** bound when two formals collapse onto one actual. An
/// edge naming a key absent from `map` is dropped — it references a name the
/// target scope cannot see (an internal, or a formal the call does not bind).
/// The generic "instantiate a summary at a call site".
pub fn rename(dbc: &Dbc, map: &BTreeMap<u32, u32>) -> Dbc {
    let mut out = Dbc::new();
    for (edge, bound) in dbc.iter() {
        let (Some(&hi), Some(&lo)) = (map.get(&edge.hi), map.get(&edge.lo)) else {
            continue;
        };
        if hi == lo {
            // Two formals mapped to one actual: `x − x ≤ c` is either trivial
            // (c ≥ 0) or a contradiction we conservatively do not propagate.
            continue;
        }
        let dk = DiffKey::new(hi, lo);
        let cur = out.get(&dk).limit;
        out.set(
            dk,
            MaxBound {
                limit: cur.min(bound.limit),
            },
        );
    }
    out
}

/// Tighten `into` with every edge of `from` (per-key **minimum** bound) — absorb
/// an instantiated summary or an assumed precondition into a state, only ever
/// narrowing it. The generic "apply a summary / assumption to the caller state".
pub fn tighten_into(into: &mut Dbc, from: &Dbc) {
    for (edge, bound) in from.iter() {
        tighten(into, *edge, bound.limit);
    }
}

/// Materialise every transitively-provable difference among `keys` as a **direct**
/// stored edge — [`tighten_into`] of a [`summarize`] over `keys`. The sparse domain
/// never eagerly closes, so a relation two control-flow paths hold in *different*
/// transitive forms would not survive their syntactic merge; closing the key
/// subgraph first pins each such relation as a one-hop edge. Only ever tightens,
/// so it changes what a *capped* query can reach, never soundness.
///
/// Every row is read off the store as it stood on entry, and only then applied,
/// so the result is exactly that summary absorbed — without materialising it.
pub fn close_over(dbc: &mut Dbc, keys: &[u32], max_hops: u32) {
    if keys.is_empty() {
        return;
    }
    let graph = Graph::of(dbc);
    let found: Vec<_> = closure_edges(&graph, keys, max_hops).collect();
    for (dk, c) in found {
        tighten(dbc, dk, c);
    }
}

/// Instantiate `summary` (a callee's postcondition over its formal interface)
/// at a call site and absorb it into the caller state `into`: [`rename`] the
/// formals through `map` (formal → actual), then [`tighten_into`] the result.
/// The one call the caller makes at each call site — "apply this callee summary
/// here". Only ever tightens `into` (sound); a formal the map omits is dropped
/// by `rename` (the caller cannot name it).
pub fn instantiate_into(into: &mut Dbc, summary: &Dbc, map: &BTreeMap<u32, u32>) {
    tighten_into(into, &rename(summary, map));
}

/// The **intersection** of several difference-bound stores: the relations
/// *every* input proves, each at its loosest bound. A key survives only when
/// present in all inputs — an edge absent from one reads ⊤ there, so the per-key
/// [`crate::dataflow::lattice::Lattice::join`] (the looser bound wins) drops it.
/// The generic "a fact holds only if all sources establish it": a procedure's
/// assumable entry precondition is the intersection over its call sites — a
/// bound is safe to assume at entry only when *every* caller guarantees it.
/// Empty input yields the empty store (⊤, nothing proven).
pub fn intersect(summaries: &[Dbc]) -> Dbc {
    let Some((first, rest)) = summaries.split_first() else {
        return Dbc::new();
    };
    rest.iter().fold(first.clone(), |acc, s| acc.join(s))
}

#[cfg(test)]
mod tests {
    use std::slice;

    use super::*;
    use crate::relational::query_diff;

    fn edge(dbc: &mut Dbc, hi: u32, lo: u32, c: i128) {
        dbc.set(DiffKey::new(hi, lo), MaxBound { limit: c });
    }

    #[test]
    fn test_summarize_preserves_interface_queries_and_drops_internals() {
        // Chain over keys 0<1<2<3: 0−1≤−1, 1−2≤0, 2−3≤−1. Interface = {0, 3}
        // (drop the internal 1, 2). The summary must carry the composed 0−3 ≤ −2
        // and name no internal key.
        let mut dbc = Dbc::new();
        edge(&mut dbc, 0, 1, -1);
        edge(&mut dbc, 1, 2, 0);
        edge(&mut dbc, 2, 3, -1);
        let s = summarize(&dbc, &[0, 3], 8);
        assert_eq!(query_diff(&s, 0, 3, 8), -2, "composed interface bound kept");
        assert!(
            s.iter()
                .all(|(k, _)| (k.hi == 0 || k.hi == 3) && (k.lo == 0 || k.lo == 3)),
            "no internal key survives a summary"
        );
    }

    #[test]
    fn test_summarize_query_never_tighter_than_original() {
        // Soundness: for every interface pair, the summary's query is ≥ (never
        // tighter than) the original's — cross-checked over a small ladder.
        let mut dbc = Dbc::new();
        edge(&mut dbc, 0, 1, -1);
        edge(&mut dbc, 1, 2, 2);
        edge(&mut dbc, 2, 3, -3);
        let iface = [0u32, 1, 2, 3];
        let s = summarize(&dbc, &iface, 8);
        for &hi in &iface {
            for &lo in &iface {
                assert!(
                    query_diff(&s, hi, lo, 8) >= query_diff(&dbc, hi, lo, 8),
                    "summary tightened {hi}−{lo}"
                );
            }
        }
    }

    #[test]
    fn test_rename_instantiates_a_summary_onto_caller_keys() {
        // A callee summary `ret(0) − size(1) ≤ −1` (i.e. ret > size). At a call
        // site the actuals are ret→10, size→11. After rename the caller must be
        // able to prove `10 − 11 ≤ −1`.
        let mut summary = Dbc::new();
        edge(&mut summary, 0, 1, -1);
        let map = BTreeMap::from([(0u32, 10u32), (1, 11)]);
        let inst = rename(&summary, &map);
        assert_eq!(query_diff(&inst, 10, 11, 4), -1);
        // A summary edge over an unmapped internal key is dropped.
        let mut with_internal = Dbc::new();
        edge(&mut with_internal, 0, 5, -1); // 5 is not in the map
        assert_eq!(rename(&with_internal, &map).iter().count(), 0);
    }

    #[test]
    fn test_tighten_into_narrows_never_loosens() {
        let mut into = Dbc::new();
        edge(&mut into, 0, 1, 3); // loose
        let mut from = Dbc::new();
        edge(&mut from, 0, 1, -1); // tighter
        edge(&mut from, 2, 3, 5); // new
        tighten_into(&mut into, &from);
        assert_eq!(into.get(&DiffKey::new(0, 1)).limit, -1, "tightened");
        assert_eq!(
            into.get(&DiffKey::new(2, 3)).limit,
            5,
            "absorbed the new edge"
        );
        // A looser `from` edge never loosens `into`.
        let mut loose = Dbc::new();
        edge(&mut loose, 0, 1, 100);
        tighten_into(&mut into, &loose);
        assert_eq!(into.get(&DiffKey::new(0, 1)).limit, -1, "stayed tight");
    }

    #[test]
    fn test_instantiate_into_applies_a_renamed_summary_to_the_caller() {
        // The one call a caller makes per call site: instantiate a callee summary
        // (formals 0,1) with actuals 0→10, 1→11 and absorb it. The caller then
        // proves the instantiated bound, and a pre-existing looser caller edge is
        // tightened, never loosened.
        let mut summary = Dbc::new();
        edge(&mut summary, 0, 1, -2);
        let mut caller = Dbc::new();
        edge(&mut caller, 10, 11, 5); // a loose pre-existing bound
        let map = BTreeMap::from([(0u32, 10u32), (1, 11)]);
        instantiate_into(&mut caller, &summary, &map);
        assert_eq!(
            query_diff(&caller, 10, 11, 4),
            -2,
            "instantiated + tightened"
        );
    }

    #[test]
    fn test_summarize_then_instantiate_carries_an_arbitrary_relation_end_to_end() {
        // Universality: the keys are opaque, so the pipeline carries *any* relation,
        // not a container size. A callee proves a chain `a − mid − b ≤ -3` over
        // internals; summarising onto its interface {a=0, b=3} yields `0 − 3 ≤ -3`;
        // instantiating at a call site (a→100, b→200) lets the caller prove
        // `100 − 200 ≤ -3` — whatever those keys mean (an index, a length, an
        // offset), never learned by the kernel.
        let mut callee = Dbc::new();
        edge(&mut callee, 0, 1, -1);
        edge(&mut callee, 1, 2, -1);
        edge(&mut callee, 2, 3, -1);
        let summary = summarize(&callee, &[0, 3], 8);
        let mut caller = Dbc::new();
        let map = BTreeMap::from([(0u32, 100u32), (3, 200)]);
        instantiate_into(&mut caller, &summary, &map);
        assert_eq!(query_diff(&caller, 100, 200, 4), -3);
    }

    #[test]
    fn test_close_over_makes_a_transitive_relation_one_hop() {
        // Chain 0−1≤−1, 1−2≤0, 2−3≤−1: 0−3 is only a 3-hop composition. After
        // closing over all four keys, the same bound is a DIRECT edge, so a
        // 1-hop-capped query already sees it — the property `close_fields` exists
        // to provide (survive a sparse merge).
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, -1);
        edge(&mut d, 1, 2, 0);
        edge(&mut d, 2, 3, -1);
        let keys = [0u32, 1, 2, 3];
        // The uncapped answer for every pair, snapshotted before closing.
        let before: Vec<i128> = keys
            .iter()
            .flat_map(|&hi| keys.iter().map(move |&lo| (hi, lo)))
            .map(|(hi, lo)| query_diff(&d, hi, lo, 8))
            .collect();
        close_over(&mut d, &keys, 8);
        assert_eq!(query_diff(&d, 0, 3, 8), -2);
        // The 3-hop bound is now reachable in ONE hop.
        assert_eq!(query_diff(&d, 0, 3, 1), -2, "closed to a direct edge");
        // Closure changes no uncapped query answer — it materialises facts already
        // provable, never inventing a tighter (unsound) one nor loosening any.
        let after: Vec<i128> = keys
            .iter()
            .flat_map(|&hi| keys.iter().map(move |&lo| (hi, lo)))
            .map(|(hi, lo)| query_diff(&d, hi, lo, 8))
            .collect();
        assert_eq!(
            before, after,
            "closure preserves every uncapped query answer"
        );
    }

    #[test]
    fn test_interprocedural_chain_summarize_rename_tighten() {
        // End-to-end, the dijkstra shape. Callee `push(size=key0, ret=h.size()
        // at exit=key1)` proves the postcondition `h.size() ≥ size + 1`, i.e.
        // `size − ret ≤ −1`, through an internal temp (key 2) that must not leak.
        let mut callee = Dbc::new();
        edge(&mut callee, 0, 2, 0); //  size − tmp ≤ 0
        edge(&mut callee, 2, 1, -1); // tmp  − ret ≤ −1   ⟹ size − ret ≤ −1
        let summary = summarize(&callee, &[0, 1], 8);

        // Caller: hsize=key20, heapSize=key21. Instantiate the summary with the
        // formals size→hsize(20), ret→heapSize(21), absorb it, and prove the
        // loop invariant `hsize < heapSize` (`hsize − heapSize ≤ −1`).
        let map = BTreeMap::from([(0u32, 20u32), (1, 21)]);
        let inst = rename(&summary, &map);
        let mut caller = Dbc::new();
        tighten_into(&mut caller, &inst);
        assert_eq!(
            query_diff(&caller, 20, 21, 4),
            -1,
            "the callee postcondition proves hsize < heapSize in the caller"
        );
    }
    #[test]
    fn test_intersect_keeps_only_common_relations_at_the_loosest_bound() {
        // D1 proves `0-1 <= -1` and `2-3 <= 0`; D2 proves `0-1 <= 0` and `4-5 <= 1`.
        // The intersection keeps only the shared key `0-1`, at the LOOSER bound
        // (max(-1, 0) = 0 — a caller guarantees only the weaker of the two).
        let mut d1 = Dbc::new();
        edge(&mut d1, 0, 1, -1);
        edge(&mut d1, 2, 3, 0);
        let mut d2 = Dbc::new();
        edge(&mut d2, 0, 1, 0);
        edge(&mut d2, 4, 5, 1);
        let i = intersect(&[d1, d2]);
        assert_eq!(
            query_diff(&i, 0, 1, 4),
            0,
            "the shared bound at its loosest"
        );
        assert_eq!(
            query_diff(&i, 2, 3, 4),
            POS_INF,
            "a one-sided edge is dropped"
        );
        assert_eq!(
            query_diff(&i, 4, 5, 4),
            POS_INF,
            "a one-sided edge is dropped"
        );
    }

    #[test]
    fn test_intersect_of_empty_and_singleton() {
        assert_eq!(
            intersect(&[]).iter().count(),
            0,
            "empty input is the empty store"
        );
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, -2);
        assert_eq!(query_diff(&intersect(slice::from_ref(&d)), 0, 1, 4), -2);
    }
}
