//! `Graph` — the constraint store laid out for a bounded relaxation.
//!
//! What is pinned here: the layout reads the store once and must not let the
//! *insertion order* of the edges change an answer, because the domain's hop
//! budget makes the key numbering observable in what gets elided; and
//! [`Graph::tighten`] must keep the graph answering for the store as it now
//! stands, refusing an endpoint it holds no node for so the caller re-lays it
//! out rather than reading a stale graph.

use crate::interval::NEG_INF;
use crate::relational::{
    query_diff, query_diff_bound, BudgetUse, Dbc, DiffBound, DiffKey, Graph, MaxBound,
};

fn edge(dbc: &mut Dbc, hi: u32, lo: u32, c: i128) {
    dbc.set(DiffKey::new(hi, lo), MaxBound { limit: c });
}

#[test]
fn test_graph_relax_does_not_depend_on_the_order_edges_were_inserted() {
    // Two stores holding the same edges, inserted in opposite orders, must
    // relax to the same row AND the same stopping reason. A layout that let
    // the store's iteration order reach the answer would make an elision
    // flicker with an unrelated change to how terms were interned.
    let edges = [(0u32, 1u32, -1i128), (1, 2, -1), (2, 0, 3), (0, 3, -2)];
    let mut forward = Dbc::new();
    for &(hi, lo, c) in &edges {
        edge(&mut forward, hi, lo, c);
    }
    let mut reverse = Dbc::new();
    for &(hi, lo, c) in edges.iter().rev() {
        edge(&mut reverse, hi, lo, c);
    }
    for lo in 0..4u32 {
        assert_eq!(
            Graph::of(&forward).relax(lo, 4),
            Graph::of(&reverse).relax(lo, 4),
            "relax({lo}) read the edge insertion order"
        );
    }
}

#[test]
fn test_graph_relax_of_a_source_the_store_never_names_reaches_only_itself() {
    // The degenerate layout: no edge mentions the source, so it is not a
    // node and the walk finds nothing to relax — it converges with the
    // source alone at distance zero.
    let mut d = Dbc::new();
    edge(&mut d, 1, 2, -1);
    let (row, budget) = Graph::of(&d).relax(9, 4);
    assert_eq!(row.get(9), Some(0), "the source is always at distance 0");
    assert_eq!(row.get(1), None, "nothing else is reachable");
    assert_eq!(budget, BudgetUse::Converged);
}

#[test]
fn test_graph_tighten_mirrors_a_store_tightening() {
    // `pin_pairs` keeps one graph in step with the edges it pins rather than
    // re-reading the store per row, so the mirror must yield exactly what a
    // fresh layout of the tightened store would — both for an edge the layout
    // held and for one it did not.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, 0); // 1 − 0 ≤ 0
    edge(&mut d, 2, 1, 0); // 2 − 1 ≤ 0
    let mut g = Graph::of(&d);
    assert!(
        g.tighten(DiffKey::new(1, 0), -5),
        "an existing edge narrows"
    );
    assert!(
        g.tighten(DiffKey::new(2, 0), -1),
        "a new one-hop edge is added"
    );
    edge(&mut d, 1, 0, -5);
    edge(&mut d, 2, 0, -1);
    for lo in 0..3u32 {
        assert_eq!(
            g.relax(lo, 4),
            Graph::of(&d).relax(lo, 4),
            "the mirrored graph diverged from a fresh layout at {lo}"
        );
    }
}

#[test]
fn test_graph_tighten_of_an_endpoint_it_has_no_node_for_reports_false() {
    // `false` is the caller's cue to lay the graph out afresh. A `true` here
    // would let a pinned bound whose endpoint the layout never saw be silently
    // dropped before the next row walks — a lost relation, not a slower one.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, -1);
    let mut g = Graph::of(&d);
    assert!(
        !g.tighten(DiffKey::new(9, 1), 0),
        "9 is no node of the layout"
    );
    assert!(
        !g.tighten(DiffKey::new(1, 9), 0),
        "9 is no node of the layout"
    );
    // The refusal changed nothing the graph already proved.
    assert_eq!(query_diff(&d, 1, 0, 4), -1);
    assert_eq!(g.relax(0, 4), Graph::of(&d).relax(0, 4));
}

#[test]
fn test_graph_relax_on_an_empty_store_converges_at_the_source() {
    // No edge names the source, so the first round finds nothing to relax.
    let (row, budget) = Graph::of(&Dbc::new()).relax(3, 4);
    assert_eq!(row.get(3), Some(0));
    assert_eq!(budget, BudgetUse::Converged);
}

#[test]
fn test_graph_relax_with_no_rounds_reports_exhaustion_and_only_the_source() {
    // A zero budget attempts no composition, whatever the store holds.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, -1);
    let (row, budget) = Graph::of(&d).relax(0, 0);
    assert_eq!(row.get(0), Some(0));
    assert_eq!(row.get(1), None);
    assert_eq!(budget, BudgetUse::Exhausted);
}

#[test]
fn test_graph_relax_that_settles_in_its_last_round_reports_convergence() {
    // Reddens when the classification stops at the round cap: the one round
    // improves node 1, and nothing is left to do, yet the answer was `Exhausted`.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, 5);
    let (row, budget) = Graph::of(&d).relax(0, 1);
    assert_eq!(row.get(1), Some(5));
    assert_eq!(budget, BudgetUse::Converged);
}

#[test]
fn test_graph_relax_cut_short_by_its_budget_still_reports_exhaustion() {
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, 5);
    edge(&mut d, 2, 1, 5);
    assert_eq!(Graph::of(&d).relax(0, 1).1, BudgetUse::Exhausted);
}

#[test]
fn test_graph_relax_reaches_exactly_as_far_as_the_round_budget() {
    // Each round extends the walk by one edge: a chain of three needs three
    // rounds to reach its far end, and a fourth shows nothing more improves.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, -1);
    edge(&mut d, 2, 1, -1);
    edge(&mut d, 3, 2, -1);
    let graph = Graph::of(&d);
    assert_eq!(graph.relax(0, 2).0.get(2), Some(-2));
    assert_eq!(graph.relax(0, 2).0.get(3), None);
    assert_eq!(graph.relax(0, 3).0.get(3), Some(-3));
    assert_eq!(graph.relax(0, 4).1, BudgetUse::Converged);
}

#[test]
fn test_graph_relax_on_a_sparse_key_space_matches_the_dense_layout() {
    // Keys past the dense-table limit take the sorted layout, and must answer
    // what the dense layout answers for the same shape.
    const LOW: u32 = 4_000;
    const MID: u32 = 5_000;
    const HIGH: u32 = 9_000;
    let mut sparse = Dbc::new();
    edge(&mut sparse, MID, LOW, -1);
    edge(&mut sparse, HIGH, MID, 2);
    let mut dense = Dbc::new();
    edge(&mut dense, 1, 0, -1);
    edge(&mut dense, 2, 1, 2);
    let (sparse_row, _) = Graph::of(&sparse).relax(LOW, 4);
    let (dense_row, _) = Graph::of(&dense).relax(0, 4);
    assert_eq!(sparse_row.get(MID), dense_row.get(1));
    assert_eq!(sparse_row.get(HIGH), dense_row.get(2));
    assert_eq!(sparse_row.get(HIGH), Some(1));
}

#[test]
fn test_graph_tighten_keeps_the_tighter_of_a_laid_out_edge() {
    // A mirrored tightening narrows an edge the layout already holds, and a
    // looser one must not widen it back.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, -5);
    let mut g = Graph::of(&d);
    assert!(g.tighten(DiffKey::new(1, 0), 100));
    assert_eq!(g.relax(0, 4).0.get(1), Some(-5));
    assert!(g.tighten(DiffKey::new(1, 0), -9));
    assert_eq!(g.relax(0, 4).0.get(1), Some(-9));
}

#[test]
fn test_graph_tighten_keeps_the_minimum_of_an_added_edge() {
    // `0 → 2` is not laid out (the layout holds `0 → 1 → 2`, at 0), so the first
    // tighten adds it; a looser second tighten of the same pair must keep the first.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, 0);
    edge(&mut d, 2, 1, 0);
    let mut g = Graph::of(&d);
    assert!(g.tighten(DiffKey::new(2, 0), -1));
    assert!(g.tighten(DiffKey::new(2, 0), 7));
    assert_eq!(g.relax(0, 4).0.get(2), Some(-1));
}

#[test]
fn test_row_get_is_none_off_the_row_and_iter_is_in_key_order() {
    let mut d = Dbc::new();
    edge(&mut d, 3, 0, 1);
    edge(&mut d, 1, 0, 4);
    let (row, _) = Graph::of(&d).relax(0, 4);
    assert_eq!(row.get(2), None);
    assert_eq!(row.iter().collect::<Vec<_>>(), vec![(0, 0), (1, 4), (3, 1)]);
}

#[test]
fn test_row_reaches_bottom_for_a_bottom_edge_from_the_source() {
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, NEG_INF);
    let (row, _) = Graph::of(&d).relax(0, 4);
    assert!(row.reaches_bottom());
    let mut clean = Dbc::new();
    edge(&mut clean, 1, 0, 3);
    assert!(!Graph::of(&clean).relax(0, 4).0.reaches_bottom());
}

#[test]
fn test_row_reaches_bottom_through_a_bottom_edge_at_positive_distance() {
    // The ⊥ edge is reached at distance 5, and `5 + NEG_INF` saturates to a
    // finite value that no longer equals ⊥. A composed ⊥ must stay ⊥, or the
    // reader misses an unsatisfiable store.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, 5);
    edge(&mut d, 2, 1, NEG_INF);
    let (row, _) = Graph::of(&d).relax(0, 4);
    assert!(row.reaches_bottom());
}

#[test]
fn test_query_diff_bound_is_infeasible_through_a_bottom_edge_at_positive_distance() {
    // The same store asked as a proof: a contradictory store must report
    // `Infeasible`, not the finite bound the saturated sum produces.
    let mut d = Dbc::new();
    edge(&mut d, 1, 0, 5);
    edge(&mut d, 2, 1, NEG_INF);
    assert_eq!(query_diff_bound(&d, 2, 0, 4), DiffBound::Infeasible);
}

/// What one relaxation per key, read through its row, answers for `keys`.
fn bounds_by_rows(graph: &Graph, keys: &[u32], max_hops: u32) -> Vec<(DiffKey, i128)> {
    let mut found = Vec::new();
    for &lo in keys {
        let (row, _) = graph.relax(lo, max_hops);
        for &hi in keys {
            match row.get(hi) {
                Some(bound) if hi != lo => found.push((DiffKey::new(hi, lo), bound)),
                _ => {}
            }
        }
    }
    found
}

/// A store with a cycle, a key that only receives edges (3) and a negative
/// chain, so the shared buffers are reused across walks of different reach.
fn mixed_store() -> Dbc {
    let mut d = Dbc::new();
    for (hi, lo, c) in [
        (0u32, 1u32, -1i128),
        (1, 2, -1),
        (2, 0, 3),
        (3, 0, -2),
        (5, 4, 7),
    ] {
        edge(&mut d, hi, lo, c);
    }
    d
}

const HOP_BUDGETS: [u32; 4] = [0, 1, 2, 8];

#[test]
fn test_graph_bounds_among_matches_one_relaxation_per_key() {
    let graph = Graph::of(&mixed_store());
    let keys = [0u32, 1, 2, 3, 4, 5];
    for max_hops in HOP_BUDGETS {
        assert_eq!(
            graph.bounds_among(&keys, max_hops),
            bounds_by_rows(&graph, &keys, max_hops),
            "max_hops={max_hops}"
        );
    }
}

#[test]
fn test_graph_bounds_among_skips_a_key_the_store_never_names() {
    let graph = Graph::of(&mixed_store());
    let keys = [9u32, 0, 42, 2];
    assert_eq!(
        graph.bounds_among(&keys, 8),
        bounds_by_rows(&graph, &keys, 8)
    );
    assert!(graph.bounds_among(&[9, 42], 8).is_empty());
}

#[test]
fn test_graph_bounds_among_reads_an_edge_tightened_after_the_layout() {
    let mut graph = Graph::of(&mixed_store());
    // Key 3 had no out-edge when the graph was laid out; this gives it one.
    assert!(graph.tighten(DiffKey::new(1, 3), 5));
    let keys = [0u32, 1, 2, 3];
    let found = graph.bounds_among(&keys, 8);
    assert_eq!(found, bounds_by_rows(&graph, &keys, 8));
    assert!(found.contains(&(DiffKey::new(1, 3), 5)));
}

#[test]
fn test_graph_bounds_among_of_no_key_is_empty() {
    assert!(Graph::of(&mixed_store()).bounds_among(&[], 8).is_empty());
}
