//! Tests for the fixpoint engines re-exported by `dataflow`.

use std::iter;

use super::*;

#[test]
fn empty_candidates_yield_empty_set() {
    let out = grow_fixpoint::<u32, _>(&[], |_, _| true);
    assert!(out.is_empty());
}

#[test]
fn admits_none_stays_empty() {
    let out = grow_fixpoint(&[1, 2, 3], |_, _| false);
    assert!(out.is_empty());
}

#[test]
fn admits_all_in_one_round() {
    let out = grow_fixpoint(&[1, 2, 3], |_, _| true);
    assert_eq!(out, HashSet::from([1, 2, 3]));
}

#[test]
fn transitive_dependency_needs_multiple_rounds() {
    // 3 joins only once 2 is in; 2 only once 1 is in — a chain that a
    // single pass in ascending order would miss the tail of, forcing
    // the fixpoint to re-scan.
    let deps = |n: u32, set: &HashSet<u32>| match n {
        1 => true,
        2 => set.contains(&1),
        3 => set.contains(&2),
        _ => false,
    };
    // Reverse order stresses the re-scan: 3 and 2 are rejected on the
    // first sighting, admitted on later rounds.
    let out = grow_fixpoint(&[3, 2, 1], deps);
    assert_eq!(out, HashSet::from([1, 2, 3]));
}

#[test]
fn propagate_follows_transitive_edges_from_seeds() {
    // Edges 1→2→3, 4 isolated. Seeding {1} taints 1,2,3 but not 4.
    let succ = |n: u32| match n {
        1 => vec![2],
        2 => vec![3],
        _ => vec![],
    };
    let out = propagate([1u32], succ);
    assert_eq!(out, HashSet::from([1, 2, 3]));
}

#[test]
fn propagate_handles_cycles_without_looping() {
    // A cycle 1→2→1 must terminate (each node enqueued once).
    let succ = |n: u32| match n {
        1 => vec![2],
        2 => vec![1],
        _ => vec![],
    };
    let out = propagate([1u32], succ);
    assert_eq!(out, HashSet::from([1, 2]));
}

#[test]
fn grow_fixpoint_terminates_under_a_non_monotone_predicate() {
    // The append-only bounded set makes termination *structural*, so
    // even a non-monotone predicate (admits n only while 2 is ABSENT —
    // it stops holding once 2 joins) must still terminate. It converges
    // to an order-dependent set, but it does not loop forever.
    let non_monotone = |n: u32, set: &HashSet<u32>| match n {
        2 => true,
        _ => !set.contains(&2),
    };
    // No assertion on the exact set (it is order-dependent by design);
    // the test's contract is simply that this returns at all.
    let out = grow_fixpoint(&[1, 2, 3], non_monotone);
    assert!(out.contains(&2));
}

#[test]
fn grow_fixpoint_result_is_order_independent_for_monotone_predicate() {
    // A monotone chain 1→2→3; the converged set must be identical
    // regardless of candidate ordering — the engine's core guarantee.
    let deps = |n: u32, set: &HashSet<u32>| match n {
        1 => true,
        2 => set.contains(&1),
        3 => set.contains(&2),
        _ => false,
    };
    let ascending = grow_fixpoint(&[1, 2, 3], deps);
    let descending = grow_fixpoint(&[3, 2, 1], deps);
    let with_dupes = grow_fixpoint(&[3, 3, 1, 2, 2, 1], deps);
    assert_eq!(ascending, HashSet::from([1, 2, 3]));
    assert_eq!(ascending, descending);
    assert_eq!(ascending, with_dupes);
}

#[test]
fn propagate_taints_from_multiple_seeds_and_excludes_isolated_nodes() {
    // Edges 1→2, 3→4; 5 isolated. Seeds {1,3} taint {1,2,3,4}, never 5.
    let succ = |n: u32| match n {
        1 => vec![2],
        3 => vec![4],
        _ => vec![],
    };
    let out = propagate([1u32, 3u32], succ);
    assert_eq!(out, HashSet::from([1, 2, 3, 4]));
}

#[test]
fn propagate_with_no_seeds_is_empty_and_never_calls_successors() {
    let mut calls = 0u32;
    let out = propagate(iter::empty(), |_n| {
        calls += 1;
        Vec::<u32>::new()
    });
    assert!(out.is_empty());
    assert_eq!(calls, 0);
}

#[test]
fn propagate_includes_ids_the_successor_relation_invents() {
    // The kernel has no universe to bound against: an id yielded by
    // `successors` joins the result verbatim, and is itself expanded.
    // Bounding the relation is the caller's contract.
    let succ = |n: u32| match n {
        1 => vec![99],
        99 => vec![100],
        _ => vec![],
    };
    let out = propagate([1u32], succ);
    assert_eq!(out, HashSet::from([1, 99, 100]));
}

#[test]
fn propagate_handles_a_successor_pointing_back_to_a_seed() {
    // 1(seed)→2→1: the back-edge to the seed must not re-enqueue it.
    let succ = |n: u32| match n {
        1 => vec![2],
        2 => vec![1],
        _ => vec![],
    };
    let out = propagate([1u32], succ);
    assert_eq!(out, HashSet::from([1, 2]));
}

#[test]
fn nodes_on_cycle_flags_a_direct_self_loop() {
    // 0 → 0 (self-loop), 1 → 0 (acyclic feeder). Only 0 is on a cycle.
    let succ = vec![vec![0], vec![0]];
    assert_eq!(nodes_on_cycle(&succ), HashSet::from([0]));
}

#[test]
fn nodes_on_cycle_flags_every_member_of_a_cycle() {
    // 0 → 1 → 2 → 0 (a 3-cycle). All three are on it.
    let succ = vec![vec![1], vec![2], vec![0]];
    assert_eq!(nodes_on_cycle(&succ), HashSet::from([0, 1, 2]));
}

#[test]
fn nodes_on_cycle_excludes_an_acyclic_chain() {
    // 0 → 1 → 2 (leaf). No node reaches itself.
    let succ = vec![vec![1], vec![2], vec![]];
    assert!(nodes_on_cycle(&succ).is_empty());
}

#[test]
fn nodes_on_cycle_flags_only_the_cyclic_part_of_a_mixed_graph() {
    // 0 → 1 → 2 → 1 (2-cycle {1,2}); 0 feeds it but is not on it; 3 is
    // isolated. Only 1 and 2 are on a cycle.
    let succ = vec![vec![1], vec![2], vec![1], vec![]];
    assert_eq!(nodes_on_cycle(&succ), HashSet::from([1, 2]));
}

#[test]
fn nodes_on_cycle_empty_graph_is_empty() {
    assert!(nodes_on_cycle(&[]).is_empty());
}

#[test]
fn test_nodes_on_cycle_an_out_of_range_edge_leads_nowhere_instead_of_panicking() {
    // Node 0 has a real self-loop and an edge to an id that is not a node;
    // node 1's only out-edge is such an id. The bogus edge must neither
    // abort the search nor invent a cycle: it leads nowhere.
    let succ = vec![vec![0, 42], vec![7]];
    assert_eq!(nodes_on_cycle(&succ), HashSet::from([0]));
}

#[test]
fn iterate_to_fixpoint_converges_and_stops_early() {
    // A saturating counter: each round adds 1 until it reaches 3, then
    // stays. The fixpoint is 3, reached on round 3; round 4 leaves it
    // unchanged and breaks. So it converges at iteration 4 (the first
    // round that produced no change).
    let out = iterate_to_fixpoint(0u32, 8, |&n| (n + 1).min(3));
    assert_eq!(out.state, 3);
    assert!(out.converged);
    assert_eq!(out.iterations, 4);
}

#[test]
fn iterate_to_fixpoint_hits_cap_without_converging() {
    // A step that never stabilises (always increments) must exhaust the
    // cap: `converged == false`, `iterations == max_iters`, and the
    // state is the last widening (5 increments from 0).
    let out = iterate_to_fixpoint(0u32, 5, |&n| n + 1);
    assert_eq!(out.state, 5);
    assert!(!out.converged);
    assert_eq!(out.iterations, 5);
}

#[test]
fn iterate_to_fixpoint_single_round_on_an_idempotent_step() {
    // A step that returns its input unchanged converges on the first
    // round — one `step` call, immediately stable.
    let out = iterate_to_fixpoint(42u32, 8, |&n| n);
    assert_eq!(out.state, 42);
    assert!(out.converged);
    assert_eq!(out.iterations, 1);
}

#[test]
fn iterate_to_fixpoint_counts_rounds_on_a_known_chain() {
    // Doubling until ≥ 10 then clamping: 1→2→4→8→10→10. The clamp makes
    // 10 a fixpoint reached on round 5; round 6 confirms stability.
    let out = iterate_to_fixpoint(1u32, 16, |&n| if n >= 10 { 10 } else { n * 2 });
    assert_eq!(out.state, 10);
    assert!(out.converged);
    assert_eq!(out.iterations, 6);
}

#[test]
fn iterate_to_fixpoint_terminates_on_whole_state_equality() {
    // A `Vec` lattice: each round appends the next id until the set
    // covers {0,1,2}, then a canonical rebuild yields an equal vec and
    // the loop stops on `state == prev` (whole-value equality, the
    // ownership walker's convergence shape).
    let step = |prev: &Vec<u32>| {
        let mut next = prev.clone();
        let missing = [0u32, 1, 2].into_iter().find(|k| !next.contains(k));
        if let Some(k) = missing {
            next.push(k);
        }
        next
    };
    let out = iterate_to_fixpoint(Vec::<u32>::new(), 8, step);
    assert_eq!(out.state, vec![0, 1, 2]);
    assert!(out.converged);
    assert_eq!(out.iterations, 4);
}

#[test]
fn iterate_to_fixpoint_zero_cap_runs_no_rounds() {
    // A zero cap is a degenerate but well-defined case: no round runs,
    // the init state is returned verbatim, and it did not converge.
    let out = iterate_to_fixpoint(7u32, 0, |&n| n + 1);
    assert_eq!(out.state, 7);
    assert!(!out.converged);
    assert_eq!(out.iterations, 0);
}

#[test]
fn test_fixpoint_trusted_hands_the_state_only_on_convergence() {
    // The guard the private field exists for: `trusted` returns the state
    // for a converged run and refuses the cap-exhausted one, so a widening is
    // never read as a fixpoint without asking for it by name.
    let converged = iterate_to_fixpoint(42u32, 8, |&n| n);
    assert_eq!(converged.trusted(), Some(42));

    let capped = iterate_to_fixpoint(0u32, 5, |&n| n + 1);
    assert_eq!(capped.widened(), 5, "the widening stays reachable by name");
    // `widened` consumed that value; the cap-exhausted run is taken again to
    // ask `trusted` its own question, since both take the state by value.
    let capped = iterate_to_fixpoint(0u32, 5, |&n| n + 1);
    assert_eq!(capped.trusted(), None, "a capped ascent is not a fixpoint");
}

// A `max`-lattice (bottom = 0, meet = max of predecessors) is the toy
// lattice for the forward solver tests: monotone, finite height, easy to
// hand-compute. The solver pairs each state with the predecessor it arrived
// from.
fn max_meet_edges(_node: usize, preds: &[(usize, &u32)]) -> u32 {
    preds.iter().map(|&(_, &s)| s).max().unwrap_or(0)
}

/// The widened solver with no widening point: the plain join fixpoint over the
/// `max` lattice.
fn plain_solve(
    preds: &[Vec<usize>],
    entry: u32,
    transfer: impl Fn(usize, u32) -> u32,
    max_iters: u32,
) -> Fixpoint<Vec<u32>> {
    let no_widening = vec![false; preds.len()];
    forward_dataflow_widened(WidenedSolve {
        preds,
        entry,
        init: 0u32,
        widen_at: &no_widening,
        widen_delay: 0,
        meet: max_meet_edges,
        widen: max_widen_at,
        transfer,
        max_iters,
    })
}

#[test]
fn forward_dataflow_widened_propagates_along_a_linear_chain() {
    // 0→1→2→3, each node adds 1 to its in-state. Entry into node 0 is 0.
    let preds = vec![vec![], vec![0], vec![1], vec![2]];
    let fx = plain_solve(&preds, 0, |_n, i| i + 1, 16);
    assert_eq!(fx.state, vec![1, 2, 3, 4]);
}

#[test]
fn forward_dataflow_widened_meets_branches_at_a_merge() {
    // Diamond 0→{1,2}→3. Node 1 adds 10, node 2 adds 20; the merge node 3
    // meets max(out[1], out[2]) = 20 then adds 1. Confirms `meet`
    // combines several predecessor out-states.
    let preds = vec![vec![], vec![0], vec![0], vec![1, 2]];
    let fx = plain_solve(
        &preds,
        0,
        |n, i| match n {
            1 => i + 10,
            2 => i + 20,
            3 => i + 1,
            _ => i,
        },
        16,
    );
    assert_eq!(fx.state, vec![0, 10, 20, 21]);
}

#[test]
fn forward_dataflow_widened_converges_over_a_back_edge() {
    // A loop: 0→1, 1→2, 2→1 (back edge). Node 1 = min(in+1, 5) clamps the
    // lattice to finite height; node 2 forwards node 1. The back edge
    // forces the fixpoint iteration — it converges to the clamp.
    let preds = vec![vec![], vec![0, 2], vec![1]];
    let fx = plain_solve(
        &preds,
        0,
        |n, i| match n {
            1 => (i + 1).min(5),
            _ => i,
        },
        64,
    );
    assert!(fx.converged);
    assert_eq!(fx.state, vec![0, 5, 5]);
}

#[test]
fn forward_dataflow_widened_reports_convergence_and_the_cap() {
    // A converging clamped chain: `converged == true`. Node 1 saturates at 5,
    // node 2 mirrors it.
    let preds = vec![vec![], vec![0], vec![1]];
    let clamp = |n: usize, i: u32| match n {
        1 => (i + 1).min(5),
        _ => i,
    };
    let fp = plain_solve(&preds, 0, clamp, 32);
    assert!(fp.converged, "a clamped chain reaches a fixpoint");
    // The same solve capped before its first round settles must NOT be trusted.
    let capped = plain_solve(&preds, 0, clamp, 1);
    assert!(
        !capped.converged,
        "a must-analysis reads this flag to discard a capped-out solve"
    );
}

#[test]
fn back_edge_targets_marks_only_the_loop_header() {
    // Loop 0→1, 1→2, 2→1 (back edge). Node 1 is the only back-edge target
    // (its predecessor 2 has a higher index); the entry and the latch are not.
    let preds = vec![vec![], vec![0, 2], vec![1]];
    assert_eq!(back_edge_targets(&preds), vec![false, true, false]);
}

/// A widen sending any strictly-looser value straight to the ⊤ sentinel
/// (`u32::MAX`) — the finite-height discipline a difference bound uses.
fn max_widen_at(_node: usize, prev: &u32, cand: &u32) -> u32 {
    max_widen(prev, cand)
}

fn max_widen(prev: &u32, cand: &u32) -> u32 {
    if cand > prev {
        u32::MAX
    } else {
        *prev
    }
}

#[test]
fn forward_dataflow_widened_terminates_on_a_loosening_counter() {
    // An unclamped counter never converges without widening: node 1 = in + 1
    // over a back edge climbs forever. With widening at the loop header it
    // stabilises — the loosening bound jumps to the ⊤ sentinel — so the solve
    // *converges* under the same round cap that caps the plain one.
    let preds = vec![vec![], vec![0, 2], vec![1]];
    let widen_at = back_edge_targets(&preds);
    let transfer = |n: usize, i: u32| match n {
        1 => i.saturating_add(1),
        _ => i,
    };
    // No widening point: the plain join fixpoint — capped.
    let plain = plain_solve(&preds, 0, transfer, 4);
    assert!(
        !plain.converged,
        "the unclamped counter caps out without widening"
    );

    let fp = forward_dataflow_widened(WidenedSolve {
        preds: &preds,
        entry: 0u32,
        init: 0u32,
        widen_at: &widen_at,
        widen_delay: 0,
        meet: max_meet_edges,
        widen: max_widen_at,
        transfer,
        max_iters: 64,
    });
    assert!(
        fp.converged,
        "widening forces the loosening chain to stabilise"
    );
    assert_eq!(
        fp.state[1],
        u32::MAX,
        "the unbounded counter is widened to the ⊤ sentinel, not left climbing"
    );
}

#[test]
fn forward_dataflow_widened_matches_the_plain_solve_when_nothing_loosens() {
    // A clamped (converging) chain reaches its precise fixpoint within the
    // delay, so widening never fires and the widened solve is bit-identical to
    // the plain one — precision is preserved when nothing needs widening.
    let preds = vec![vec![], vec![0, 2], vec![1]];
    let widen_at = back_edge_targets(&preds);
    let clamp = |n: usize, i: u32| match n {
        1 => (i + 1).min(5),
        _ => i,
    };
    let plain = plain_solve(&preds, 0, clamp, 64);
    // A delay below a loop's precise convergence widens prematurely and loses
    // precision, so the caller sets it past the plain cap.
    let widened = forward_dataflow_widened(WidenedSolve {
        preds: &preds,
        entry: 0u32,
        init: 0u32,
        widen_at: &widen_at,
        widen_delay: 16,
        meet: max_meet_edges,
        widen: max_widen_at,
        transfer: clamp,
        max_iters: 64,
    });
    assert!(plain.converged && widened.converged);
    assert_eq!(widened.state, plain.state);
}

#[test]
fn forward_dataflow_widened_seeds_every_no_predecessor_node_with_entry() {
    // Two disconnected entry nodes (0 and 1, both no preds) each take the
    // entry state; node 2 (pred 1) flows from node 1. Entry = 7.
    let preds = vec![vec![], vec![], vec![1]];
    let fx = plain_solve(&preds, 7, |_n, i| i, 8);
    assert_eq!(fx.state, vec![7, 7, 7]);
}

#[test]
fn forward_dataflow_widened_empty_graph_yields_empty_vec() {
    let fx = plain_solve(&[], 0, |_n, i| i, 8);
    assert!(fx.state.is_empty());
}

// ─────────────────────────────────────────────────────────────────
// Property / oracle tests. Each engine is cross-checked against an
// independent brute-force reference over an exhaustive enumeration of
// small graphs, so a bug in the loop surfaces as a mismatch, not a
// hand-picked example that happens to pass.
// ─────────────────────────────────────────────────────────────────

/// BFS reachable set from `start` over a successor adjacency (the
/// independent reference `propagate` / `nodes_on_cycle` are checked
/// against).
fn reachable(start: usize, succ: &[Vec<usize>]) -> HashSet<usize> {
    let mut seen = HashSet::new();
    let mut stack = vec![start];
    while let Some(n) = stack.pop() {
        if seen.insert(n) {
            for &s in &succ[n] {
                stack.push(s);
            }
        }
    }
    seen
}

/// Enumerate every directed graph on `N` nodes (each of the `N²`
/// possible edges present/absent) and yield its successor adjacency.
fn all_digraphs<const N: usize>() -> impl Iterator<Item = Vec<Vec<usize>>> {
    let edges: Vec<(usize, usize)> = (0..N).flat_map(|i| (0..N).map(move |j| (i, j))).collect();
    let count = 1u32 << edges.len();
    (0..count).map(move |mask| {
        let mut succ = vec![Vec::new(); N];
        for (k, &(i, j)) in edges.iter().enumerate() {
            if mask & (1 << k) != 0 {
                succ[i].push(j);
            }
        }
        succ
    })
}

#[test]
fn prop_nodes_on_cycle_matches_reachability_oracle() {
    // Over all 2^9 three-node digraphs: a node is on a cycle iff one of
    // its successors can reach it back.
    for succ in all_digraphs::<3>() {
        let got = nodes_on_cycle(&succ);
        let oracle: HashSet<usize> = (0..succ.len())
            .filter(|&n| succ[n].iter().any(|&s| reachable(s, &succ).contains(&n)))
            .collect();
        assert_eq!(got, oracle, "nodes_on_cycle mismatch for succ={succ:?}");
    }
}

#[test]
fn prop_propagate_matches_bfs_reachability() {
    // Over all 2^9 three-node digraphs, seeded at node 0.
    for succ in all_digraphs::<3>() {
        let got = propagate([0u32], |n| succ[n as usize].iter().map(|&s| s as u32));
        let oracle: HashSet<u32> = reachable(0, &succ).into_iter().map(|n| n as u32).collect();
        assert_eq!(got, oracle, "propagate mismatch for succ={succ:?}");
    }
}

#[test]
fn prop_grow_fixpoint_is_order_independent_for_monotone() {
    // A monotone transitive predicate: 3 always; 2 once 3 in; 1 once 2 in.
    let admits = |n: u32, set: &HashSet<u32>| match n {
        3 => true,
        2 => set.contains(&3),
        1 => set.contains(&2),
        _ => false,
    };
    let full: HashSet<u32> = [1, 2, 3].into_iter().collect();
    // Every permutation of the candidate order converges to the same set.
    for order in [
        [1, 2, 3],
        [3, 2, 1],
        [2, 1, 3],
        [1, 3, 2],
        [2, 3, 1],
        [3, 1, 2],
    ] {
        assert_eq!(grow_fixpoint(&order, admits), full, "order {order:?}");
    }
}

#[test]
fn prop_iterate_to_fixpoint_reaches_the_least_fixpoint() {
    // A monotone climb capped at 5: reaches exactly 5 and reports converged.
    let fx = iterate_to_fixpoint(0u32, 100, |&s| (s + 1).min(5));
    assert!(fx.converged, "a bounded monotone climb must converge");
    assert_eq!(fx.state, 5);
    // Independent oracle: the least fixpoint of `s ↦ min(s+1,5)` from 0.
    let mut oracle = 0u32;
    while (oracle + 1).min(5) != oracle {
        oracle = (oracle + 1).min(5);
    }
    assert_eq!(fx.state, oracle);
}

#[test]
fn prop_forward_dataflow_widened_over_a_structured_lattice_converges() {
    // A per-node reaching-set lattice (`HashSet<u32>` under union) over a
    // 3-node loop — exercises the solver on a NON-u32 structured state and
    // proves back-edge convergence, the shape a real analysis rides.
    // 0 → 1 → 2 → 1 (back edge); entry injects {0} at node 0.
    let preds = vec![vec![], vec![0usize, 2], vec![1]];
    let meet = |_node: usize, states: &[(usize, &HashSet<u32>)]| {
        let mut acc = HashSet::new();
        for (_, s) in states {
            acc.extend(s.iter().copied());
        }
        acc
    };
    let transfer = |n: usize, mut state: HashSet<u32>| {
        state.insert(n as u32); // each node generates its own id
        state
    };
    let no_widening = vec![false; preds.len()];
    let fx = forward_dataflow_widened(WidenedSolve {
        preds: &preds,
        entry: HashSet::from([0u32]), // entry fact for no-pred nodes
        init: HashSet::new(),         // per-node init = ⊥
        widen_at: &no_widening,
        widen_delay: 0,
        meet,
        widen: |_, _prev: &HashSet<u32>, cand: &HashSet<u32>| cand.clone(),
        transfer,
        max_iters: 32,
    });
    assert!(fx.converged);
    // Node 2 sees {0,1,2}; the loop header 1 also sees all three at fixpoint.
    assert_eq!(fx.state[1], HashSet::from([0, 1, 2]));
    assert_eq!(fx.state[2], HashSet::from([0, 1, 2]));
}

// -- propagate_traced: how a node was entered -------------------------------

/// A successor relation over `u32` nodes; a node with no listed edge has none.
fn graph(edges: Vec<(u32, Vec<u32>)>) -> impl FnMut(u32) -> Vec<u32> {
    move |node| {
        edges
            .iter()
            .find(|(from, _)| *from == node)
            .map(|(_, to)| to.clone())
            .unwrap_or_default()
    }
}

/// Follows the entries back from `node` to the seed it came from, counting the steps.
fn road_to_seed(traced: &HashMap<u32, Entry<u32>>, mut node: u32) -> (u32, usize) {
    let mut steps = 0;
    while let Entry::From(previous) = traced[&node] {
        node = previous;
        steps += 1;
    }
    (node, steps)
}

#[test]
fn test_propagate_traced_a_seed_is_entered_as_a_seed() {
    let traced = propagate_traced([0], graph(vec![(0, vec![1])]));
    assert_eq!(traced[&0], Entry::Seed);
    assert_eq!(traced[&1], Entry::From(0));
}

#[test]
fn test_propagate_traced_a_seed_reached_from_another_seed_stays_a_seed() {
    let traced = propagate_traced([0, 1], graph(vec![(0, vec![1])]));
    assert_eq!(traced[&1], Entry::Seed);
}

#[test]
fn test_propagate_traced_a_seed_listed_twice_is_entered_once() {
    let traced = propagate_traced([2, 2], graph(vec![]));
    assert_eq!(traced.len(), 1);
    assert_eq!(traced[&2], Entry::Seed);
}

#[test]
fn test_propagate_traced_a_node_reached_by_two_roads_records_the_first_expansion() {
    let traced = propagate_traced(
        [0],
        graph(vec![(0, vec![1, 2]), (1, vec![3]), (2, vec![3])]),
    );
    assert_eq!(traced[&3], Entry::From(1));
}

#[test]
fn test_propagate_traced_the_seed_order_decides_which_road_is_recorded() {
    let edges = vec![(1, vec![3]), (2, vec![3])];
    assert_eq!(
        propagate_traced([1, 2], graph(edges.clone()))[&3],
        Entry::From(1)
    );
    assert_eq!(propagate_traced([2, 1], graph(edges))[&3], Entry::From(2));
}

#[test]
fn test_propagate_traced_a_node_is_entered_from_the_shortest_road_to_it() {
    let edges = vec![(0, vec![1, 3]), (1, vec![2]), (3, vec![2])];
    let traced = propagate_traced([0], graph(edges));
    assert_eq!(road_to_seed(&traced, 2), (0, 2));
}

#[test]
fn test_propagate_traced_a_node_off_every_road_from_a_seed_has_no_entry() {
    let traced = propagate_traced([0], graph(vec![(0, vec![1]), (5, vec![6])]));
    assert!(!traced.contains_key(&5));
    assert!(!traced.contains_key(&6));
}

#[test]
fn test_propagate_traced_a_cycle_terminates_and_each_node_enters_once() {
    let traced = propagate_traced([0], graph(vec![(0, vec![1]), (1, vec![0])]));
    assert_eq!(traced.len(), 2);
    assert_eq!(traced[&0], Entry::Seed);
    assert_eq!(traced[&1], Entry::From(0));
}

#[test]
fn test_propagate_traced_no_seeds_yield_no_entries() {
    let traced = propagate_traced(Vec::<u32>::new(), graph(vec![(0, vec![1])]));
    assert!(traced.is_empty());
}

#[test]
fn test_propagate_traced_a_seed_with_no_successors_is_alone() {
    let traced = propagate_traced([4], graph(vec![]));
    assert_eq!(traced.len(), 1);
    assert_eq!(traced[&4], Entry::Seed);
}

#[test]
fn test_propagate_traced_a_seed_that_is_a_successor_of_another_is_not_reentered() {
    let traced = propagate_traced([0, 1], graph(vec![(0, vec![1]), (1, vec![0])]));
    assert_eq!(traced[&0], Entry::Seed);
    assert_eq!(traced[&1], Entry::Seed);
}

#[test]
fn test_propagate_the_reached_set_is_the_key_set_of_the_traced_walk() {
    let edges = vec![(0, vec![1, 2]), (1, vec![3]), (5, vec![6])];
    let traced = propagate_traced([0], graph(edges.clone()));
    let reached = propagate([0], graph(edges));
    assert_eq!(reached, traced.keys().copied().collect::<HashSet<u32>>());
    assert_eq!(reached, HashSet::from([0, 1, 2, 3]));
}
