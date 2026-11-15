//! Interprocedural composition for the difference-bound domain — the generic
//! *summarize → instantiate → absorb* operations an assume-guarantee analysis
//! needs to carry a relation across a call boundary.
//!
//! Pure key algebra (L0, R-09): the kernel still never learns what a key means.
//!
//! `axle_sema` picks which keys form a procedure's **interface** (its
//! parameters / receiver / return), [`summarize`]s the procedure's proven
//! relations onto them, [`rename`]s the formals to a call site's actuals, and
//! [`tighten_into`] the caller state — none of which requires the kernel to
//! know a key is an Axle `ContainerSize` or a loop index.
//!
//! The whole interprocedural mechanism is three sound, deterministic operations
//! on [`Dbc`], property-tested here against the same brute-force oracle
//! `query_diff` is.

use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::relational::zone::tighten;
use crate::relational::{Dbc, DiffKey, Graph, MaxBound};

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
    for (dk, c) in Graph::of(dbc).bounds_among(interface, max_hops) {
        out.set(dk, MaxBound { limit: c });
    }
    out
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

/// Materialise every transitively-provable difference among `keys` as a
/// **direct** stored edge — [`tighten_into`] of a [`summarize`] over `keys`.
/// The sparse domain never eagerly closes, so a relation two control-flow paths
/// hold in *different* transitive forms would not survive their syntactic
/// merge; closing the key subgraph first pins each such relation as a one-hop
/// edge.
///
/// Only ever tightens, so it changes what a *capped* query can reach, never
/// soundness.
///
/// Every row is read off the store as it stood on entry, and only then applied,
/// so the result is exactly that summary absorbed — without materialising it.
pub fn close_over(dbc: &mut Dbc, keys: &[u32], max_hops: u32) {
    closure_narrows(dbc, keys, max_hops);
}

/// [`close_over`], answering whether any bound narrowed.
///
/// A relation needs two of `keys`, so a store naming fewer is left as found,
/// without being laid out.
fn closure_narrows(dbc: &mut Dbc, keys: &[u32], max_hops: u32) -> bool {
    if !names_two_of(dbc, keys) {
        return false;
    }
    let mut narrowed = false;
    for (dk, c) in Graph::of(dbc).bounds_among(keys, max_hops) {
        narrowed |= tighten(dbc, dk, c);
    }
    narrowed
}

/// Whether at least two distinct `keys` are an endpoint of some edge of `dbc`.
fn names_two_of(dbc: &Dbc, keys: &[u32]) -> bool {
    let mut first_named = None;
    dbc.iter()
        .flat_map(|(edge, _)| [edge.hi, edge.lo])
        .filter(|endpoint| keys.contains(endpoint))
        .any(|endpoint| *first_named.get_or_insert(endpoint) != endpoint)
}

/// [`close_over`] one fixed key set, repeated over the stores of one solve.
///
/// A solver closes the state of every node it visits, and most nodes hand on
/// the state they received.
///
/// The closure is a function of the store alone, so a store it once left as it
/// found it needs no second walk: the last such store is kept, and meeting it
/// again costs one comparison.
pub struct KeyClosure<'k> {
    keys: &'k [u32],
    max_hops: u32,
    /// The last store the closure narrowed nothing in.
    settled: RefCell<Option<Dbc>>,
}

impl<'k> KeyClosure<'k> {
    /// A closure over `keys`, each relaxation bounded by `max_hops`.
    pub fn over(keys: &'k [u32], max_hops: u32) -> Self {
        KeyClosure {
            keys,
            max_hops,
            settled: RefCell::new(None),
        }
    }

    /// [`close_over`] `dbc`, with the same result.
    pub fn close(&self, dbc: &mut Dbc) {
        if self.keys.is_empty() {
            return;
        }
        let mut settled = self.settled.borrow_mut();
        if settled.as_ref() == Some(&*dbc) {
            return;
        }
        if !closure_narrows(dbc, self.keys, self.max_hops) {
            *settled = Some(dbc.clone());
        }
    }
}

/// Instantiate `summary` (a callee's postcondition over its formal interface)
/// at a call site and absorb it into the caller state `into`: [`rename`] the
/// formals through `map` (formal → actual), then [`tighten_into`] the result.
/// The one call the caller makes at each call site — "apply this callee summary
/// here".
///
/// Only ever tightens `into` (sound); a formal the map omits is dropped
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
///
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
    use crate::interval::POS_INF;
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

    #[test]
    fn test_rename_collapses_two_formals_keeping_the_tighter_bound() {
        // Formals 0 and 2 both bind to actual 10, so their two edges describe one
        // difference; the tighter must survive whatever order they are visited in.
        let mut summary = Dbc::new();
        edge(&mut summary, 0, 1, -1);
        edge(&mut summary, 2, 1, 5);
        let map = BTreeMap::from([(0u32, 10u32), (2, 10), (1, 11)]);
        let inst = rename(&summary, &map);
        assert_eq!(query_diff(&inst, 10, 11, 4), -1);
        assert_eq!(inst.len(), 1);
    }

    #[test]
    fn test_rename_drops_an_edge_whose_formals_meet_on_one_actual() {
        // `x − x ≤ c` is trivial or contradictory, and rename propagates neither.
        let mut summary = Dbc::new();
        edge(&mut summary, 0, 1, -1);
        let map = BTreeMap::from([(0u32, 10u32), (1, 10)]);
        assert!(rename(&summary, &map).is_empty());
    }

    #[test]
    fn test_rename_through_an_empty_map_keeps_nothing() {
        let mut summary = Dbc::new();
        edge(&mut summary, 0, 1, -1);
        assert!(rename(&summary, &BTreeMap::new()).is_empty());
    }

    #[test]
    fn test_intersect_of_a_store_with_itself_is_the_store() {
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, -1);
        edge(&mut d, 2, 3, 0);
        assert_eq!(intersect(&[d.clone(), d.clone()]), d);
    }

    #[test]
    fn test_intersect_is_commutative_in_its_operands() {
        let mut d1 = Dbc::new();
        edge(&mut d1, 0, 1, -1);
        edge(&mut d1, 2, 3, 0);
        let mut d2 = Dbc::new();
        edge(&mut d2, 0, 1, 0);
        edge(&mut d2, 4, 5, 1);
        assert_eq!(intersect(&[d1.clone(), d2.clone()]), intersect(&[d2, d1]));
    }

    #[test]
    fn test_intersect_with_an_unconstrained_store_keeps_nothing() {
        // The loosest of ⊤ and any bound is ⊤, which the store does not hold.
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, -1);
        assert!(intersect(&[d, Dbc::new()]).is_empty());
    }

    #[test]
    fn test_summarize_emits_no_self_edge() {
        // The row from 0 reaches 0 at distance −1 through the cycle, which is a
        // fact about one key, not a relation between two.
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, -1);
        edge(&mut d, 1, 0, 0);
        let s = summarize(&d, &[0, 1], 8);
        assert!(s.iter().all(|(k, _)| k.hi != k.lo));
    }

    #[test]
    fn test_summarize_proves_only_the_direction_the_chain_supports() {
        // `1 − 5 ≤ −2` and `5 − 0 ≤ −1` chain to `1 − 0 ≤ −3`; nothing bounds
        // `0 − 1` from above, so the reverse pair must stay absent.
        let mut d = Dbc::new();
        edge(&mut d, 5, 0, -1);
        edge(&mut d, 1, 5, -2);
        let s = summarize(&d, &[0, 1], 8);
        assert_eq!(s.get(&DiffKey::new(1, 0)).limit, -3);
        assert_eq!(s.get(&DiffKey::new(0, 1)).limit, POS_INF);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn test_summarize_is_idempotent_on_its_own_interface() {
        // A summary is already closed over its interface, so summarising it again
        // must return it unchanged.
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, -1);
        edge(&mut d, 1, 2, 0);
        edge(&mut d, 2, 3, -1);
        let once = summarize(&d, &[0, 3], 8);
        assert_eq!(query_diff(&once, 0, 3, 4), -2);
        assert_eq!(summarize(&once, &[0, 3], 8), once);
    }

    #[test]
    fn test_instantiate_into_drops_a_formal_the_call_does_not_bind() {
        // Formal 2 has no actual at this call, so its edge names nothing the caller can see.
        let mut summary = Dbc::new();
        edge(&mut summary, 0, 1, -2);
        edge(&mut summary, 0, 2, -3);
        let map = BTreeMap::from([(0u32, 10u32), (1, 11)]);
        let mut caller = Dbc::new();
        instantiate_into(&mut caller, &summary, &map);
        assert_eq!(caller.len(), 1);
        assert_eq!(query_diff(&caller, 10, 11, 4), -2);
    }

    /// The stores a solve hands a closure, in the order a straight-line body
    /// produces them: an open chain, the same chain closed, and a different one.
    fn chain(first_bound: i128) -> Dbc {
        let mut d = Dbc::new();
        edge(&mut d, 0, 1, first_bound);
        edge(&mut d, 1, 2, 0);
        edge(&mut d, 2, 3, -1);
        d
    }

    const CHAIN_KEYS: [u32; 4] = [0, 1, 2, 3];
    const CHAIN_HOPS: u32 = 8;

    fn closed(mut d: Dbc) -> Dbc {
        close_over(&mut d, &CHAIN_KEYS, CHAIN_HOPS);
        d
    }

    #[test]
    fn test_key_closure_close_matches_close_over_on_every_store_of_a_sequence() {
        // The remembered store sits between unrelated ones, so a stale memory
        // would answer for the wrong store.
        let closure = KeyClosure::over(&CHAIN_KEYS, CHAIN_HOPS);
        let sequence = [
            chain(-1),
            closed(chain(-1)),
            closed(chain(-1)),
            chain(-5),
            closed(chain(-1)),
            closed(chain(-5)),
        ];
        for (at, store) in sequence.into_iter().enumerate() {
            let mut through_closure = store.clone();
            closure.close(&mut through_closure);
            assert_eq!(through_closure, closed(store), "store #{at}");
        }
    }

    #[test]
    fn test_key_closure_close_remembers_only_a_store_it_left_unchanged() {
        let closure = KeyClosure::over(&CHAIN_KEYS, CHAIN_HOPS);
        let mut open = chain(-1);
        closure.close(&mut open);
        assert_eq!(
            *closure.settled.borrow(),
            None,
            "an open store was narrowed"
        );
        let settled = open.clone();
        closure.close(&mut open);
        assert_eq!(open, settled);
        assert_eq!(*closure.settled.borrow(), Some(settled));
    }

    #[test]
    fn test_key_closure_over_no_key_leaves_the_store_alone() {
        let closure = KeyClosure::over(&[], CHAIN_HOPS);
        let mut d = chain(-1);
        closure.close(&mut d);
        assert_eq!(d, chain(-1));
    }

    #[test]
    fn test_key_closure_over_no_key_remembers_no_store() {
        let closure = KeyClosure::over(&[], CHAIN_HOPS);
        let mut d = chain(-1);
        closure.close(&mut d);
        assert_eq!(*closure.settled.borrow(), None);
    }

    #[test]
    fn test_names_two_of_an_empty_store_is_false() {
        assert!(!names_two_of(&Dbc::new(), &[0, 1, 2]));
    }

    #[test]
    fn test_names_two_of_a_store_naming_none_of_the_keys_is_false() {
        let mut d = Dbc::new();
        edge(&mut d, 7, 8, 0);
        assert!(!names_two_of(&d, &[0, 1, 2]));
    }

    #[test]
    fn test_names_two_of_one_key_named_on_several_edges_is_false() {
        // Key 1 sits on both sides, of three edges: still one key.
        let mut d = Dbc::new();
        edge(&mut d, 1, 7, 0);
        edge(&mut d, 8, 1, 0);
        edge(&mut d, 1, 9, 0);
        assert!(!names_two_of(&d, &[0, 1, 2]));
    }

    #[test]
    fn test_names_two_of_two_keys_on_separate_edges_is_true() {
        let mut d = Dbc::new();
        edge(&mut d, 1, 7, 0);
        edge(&mut d, 8, 2, 0);
        assert!(names_two_of(&d, &[0, 1, 2]));
    }

    #[test]
    fn test_names_two_of_two_keys_on_one_edge_is_true() {
        let mut d = Dbc::new();
        edge(&mut d, 2, 0, 0);
        assert!(names_two_of(&d, &[0, 1, 2]));
    }

    #[test]
    fn test_names_two_of_no_key_is_false() {
        let mut d = Dbc::new();
        edge(&mut d, 2, 0, 0);
        assert!(!names_two_of(&d, &[]));
    }

    /// The closure with every store laid out and walked, whatever it names.
    fn closed_by_walking(d: &Dbc, keys: &[u32], max_hops: u32) -> Dbc {
        let mut out = d.clone();
        for (dk, c) in Graph::of(d).bounds_among(keys, max_hops) {
            tighten(&mut out, dk, c);
        }
        out
    }

    /// The edges a grid of stores is drawn from: a chain through an outside key
    /// (9), a back edge, and an edge between two outside keys.
    const GRID_EDGES: [(u32, u32, i128); 6] = [
        (1, 0, -1),
        (9, 1, 0),
        (2, 9, -1),
        (0, 2, 5),
        (3, 2, 2),
        (8, 9, 1),
    ];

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

    #[test]
    fn test_close_over_matches_the_unconditional_walk_on_every_grid_store() {
        // Key sets that name two keys of a store, one, and none.
        let key_sets: [&[u32]; 5] = [&[0, 1, 2, 3], &[0, 2], &[3], &[3, 7], &[]];
        for store in grid_stores() {
            for keys in key_sets {
                let mut closed = store.clone();
                close_over(&mut closed, keys, CHAIN_HOPS);
                let expected = closed_by_walking(&store, keys, CHAIN_HOPS);
                assert_eq!(closed, expected, "keys {keys:?} of {store:?}");
            }
        }
    }

    #[test]
    fn test_key_closure_close_matches_close_over_along_every_grid_store() {
        // One closure across the whole grid, so its memory is tried against
        // every store that follows the one it kept.
        let keys = [0u32, 1, 2, 3];
        let closure = KeyClosure::over(&keys, CHAIN_HOPS);
        let stores = grid_stores();
        for store in stores.iter().chain(stores.iter().rev()) {
            let mut through_closure = store.clone();
            closure.close(&mut through_closure);
            let mut expected = store.clone();
            close_over(&mut expected, &keys, CHAIN_HOPS);
            assert_eq!(through_closure, expected, "{store:?}");
        }
    }
}
