//! Monotone fixpoint engines — the language-agnostic loops `axle_sema`
//! repeats by hand for its flow / call-graph analyses. Two families live
//! here:
//!
//! - **Set-growth over integer node ids** — a set that only ever *grows*,
//!   where a node joins once a monotone predicate holds of it under the
//!   set built so far (`returns_owned_string` via [`grow_fixpoint`],
//!   `may_throw` via [`propagate`], and any future whole-set /
//!   reachability taint of the same shape). The kernel owns the
//!   iterate-until-stable loop; the caller supplies the candidate ids and
//!   the predicate. [`nodes_on_cycle`] is the same family's graph query:
//!   which nodes lie on a directed cycle (the caller's recursion /
//!   feedback-loop test, e.g. "which functions are recursive").
//! - **Bounded fixpoint over an arbitrary lattice state** — a running
//!   state re-folded by a caller step until a round leaves it unchanged
//!   or a hard iteration cap elapses ([`iterate_to_fixpoint`], driving the
//!   ownership flow analysis's loop-body convergence). The kernel owns the
//!   converge-until-`state == prev` loop and the cap; the caller supplies
//!   the state, the transfer, and the branch `meet`.
//! - **Forward dataflow over an explicit control-flow graph** — a per-node
//!   lattice state solved to a fixpoint over a predecessor adjacency
//!   ([`forward_dataflow`]). The kernel owns the propagation and
//!   convergence; the caller supplies the CFG shape (predecessor lists),
//!   the entry state, the branch `meet`, and the per-node transfer. This is
//!   the reusable foundation a flow-sensitive sema analysis rides instead
//!   of hand-rolling its own forward walk + branch join + loop fixpoint.
//!
//! Nothing here names an Axle type — node ids are bare `u32` / `usize`, the
//! lattice state is a caller generic, the predicates / transfers / CFG shape
//! are the caller's data and closures — so it stays L0 (R-09).

pub mod lattice;

use std::collections::{HashSet, VecDeque};

/// Least fixpoint of a monotone set-membership relation over `u32` node
/// ids: start from the empty set and, each round, add every `candidate`
/// for which `admits(candidate, &current)` returns `true`, until a full
/// pass adds nothing. Returns the stable set.
///
/// # Contract
/// `admits` SHOULD be **monotone** in the set: once it returns `true` for a
/// node under some set `S`, it should keep returning `true` under every
/// superset of `S`. Termination itself is *structural*, not contingent on
/// monotonicity — the working set is append-only and bounded by the
/// distinct `candidates`, so it grows by at least one element each non-final
/// round and the loop runs at most `candidates.len()` productive rounds
/// regardless of the predicate. What monotonicity buys is a *well-defined
/// result*: a non-monotone predicate still terminates, but converges to a
/// set that depends on iteration order. The caller owns that invariant.
///
/// A node already in the set is never re-tested, so `admits` is called at
/// most once per (node, growth-step) pair.
pub fn grow_fixpoint<F>(candidates: &[u32], mut admits: F) -> HashSet<u32>
where
    F: FnMut(u32, &HashSet<u32>) -> bool,
{
    let mut set = HashSet::new();
    loop {
        let mut changed = false;
        for &n in candidates {
            if !set.contains(&n) && admits(n, &set) {
                set.insert(n);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    set
}

/// Least fixpoint by worklist propagation: start from `seeds`, and for
/// each node dequeued add every successor `successors(n)` not already in
/// the set (enqueuing the newcomer). Returns the reachable set.
///
/// The efficient shape for a reachability taint over a *sparse* edge
/// relation the caller can index directly — e.g. a call graph's inverse
/// (caller) edges, where a taint at `g` flows to everything that reaches
/// `g`. Each node is enqueued at most once, so `successors` is invoked at
/// most once per node and total work is `O(nodes + edges)`. Prefer this
/// over [`grow_fixpoint`] when the successor relation is available as
/// adjacency; prefer `grow_fixpoint` when membership is a whole-set
/// predicate with no cheap edge index.
///
/// # Contract
/// The caller owns the id universe: every id `successors` yields joins
/// the result verbatim — the kernel has no node table to check it
/// against, so an out-of-universe id is *not* filtered out. A caller
/// whose edge relation can name unknown ids must bound it itself (e.g.
/// a `map.get(&n)` that yields no successors for an unknown node).
pub fn propagate<F, I>(seeds: impl IntoIterator<Item = u32>, mut successors: F) -> HashSet<u32>
where
    F: FnMut(u32) -> I,
    I: IntoIterator<Item = u32>,
{
    let mut set = HashSet::new();
    let mut work: VecDeque<u32> = VecDeque::new();
    for s in seeds {
        if set.insert(s) {
            work.push_back(s);
        }
    }
    while let Some(n) = work.pop_front() {
        for m in successors(n) {
            if set.insert(m) {
                work.push_back(m);
            }
        }
    }
    set
}

/// The set of nodes that lie on a directed cycle of the graph given by its
/// successor adjacency: node `n` is included iff there is a path of length
/// ≥ 1 from `n` back to `n` — a direct self-loop `n → n`, or a longer cycle
/// through it. `succ[n]` lists the successor node indices of `n`;
/// `succ.len()` is the node count and the nodes are `0..succ.len()`.
///
/// The reusable shape for rejecting an operation a cyclic definition
/// cannot support — e.g. a caller stamping "always inline this" must
/// exclude every function on a call cycle, since the backend rejects
/// inlining a recursive definition. The kernel owns the graph search; the
/// caller owns what a node and an edge *mean* (it builds the adjacency and
/// maps the returned indices back to its own ids).
///
/// # Contract
/// Every index in `succ[n]` MUST be `< succ.len()` — the search dereferences
/// it as a node. The caller owns the id universe (mirrors [`propagate`]): it
/// builds the adjacency from an in-range index map, so an out-of-range edge
/// is a caller bug, not a filtered case.
///
/// Cost: one DFS per node, `O(V · (V + E))` overall — right for the modest
/// graphs a per-unit analysis builds; a caller with a very large, dense
/// graph should reach for a linear SCC decomposition instead.
pub fn nodes_on_cycle(succ: &[Vec<usize>]) -> HashSet<usize> {
    (0..succ.len())
        .filter(|&start| reaches_self(start, succ))
        .collect()
}

/// `true` iff a path of length ≥ 1 leads from `start` back to `start`.
/// Iterative DFS (no recursion, so a deep graph cannot overflow the stack)
/// over the successor edges, stopping as soon as `start` is re-reached.
fn reaches_self(start: usize, succ: &[Vec<usize>]) -> bool {
    let mut stack: Vec<usize> = succ[start].clone();
    let mut seen: HashSet<usize> = HashSet::new();
    while let Some(n) = stack.pop() {
        if n == start {
            return true;
        }
        if seen.insert(n) {
            stack.extend(succ[n].iter().copied());
        }
    }
    false
}

/// Outcome of [`iterate_to_fixpoint`]: the stable (or cap-widened) state,
/// the number of rounds run, and whether a fixpoint was reached before
/// the cap. `converged == false` means the cap was exhausted first — the
/// `state` is then the last computed widening, which the caller may accept
/// or react to (the ownership walker logs a debug note in that case).
pub struct Fixpoint<S> {
    /// The converged state, or the last widening if the cap was hit first.
    pub state: S,
    /// Rounds of `step` actually run (`1..=max_iters`; `0` iff
    /// `max_iters == 0`).
    pub iterations: u32,
    /// `true` iff a round left the state unchanged before the cap.
    pub converged: bool,
}

/// A bounded monotone fixpoint over an arbitrary lattice `S`: apply `step`
/// to the running state until a round leaves it unchanged (`next == prev`)
/// or `max_iters` rounds elapse, whichever comes first. Returns the final
/// state alongside whether it converged and how many rounds it took.
///
/// This is the lattice-state counterpart to [`grow_fixpoint`]: rather than
/// a growing id set, the caller carries a whole abstract state (a binding
/// lattice, an assignment set, …) and folds it each round with its own
/// transfer + branch `meet`. The kernel owns only the convergence loop.
///
/// # Contract
/// `step` SHOULD be monotone — each round only widens the lattice — so the
/// converged state is well-defined and order-independent. Termination
/// itself is *structural*, not contingent on monotonicity: the loop runs
/// at most `max_iters` rounds regardless of the step, so a non-monotone
/// step still returns (it merely converges to a state that depends on how
/// many rounds it took). Hitting the cap without convergence is sound: the
/// caller gets the last computed state — a widening that may miss
/// information but never invents it — and `converged == false` so it can
/// react (e.g. warn). The kernel names no lattice detail: `S: PartialEq`
/// is the only bound, and `step` carries all policy (the transfer, the
/// branch `meet`, any per-round bookkeeping such as forgetting
/// scope-locals or emitting diagnostics as a side effect).
pub fn iterate_to_fixpoint<S, F>(init: S, max_iters: u32, mut step: F) -> Fixpoint<S>
where
    S: PartialEq,
    F: FnMut(&S) -> S,
{
    let mut state = init;
    let mut iterations = 0;
    let mut converged = false;
    for _ in 0..max_iters {
        iterations += 1;
        let next = step(&state);
        let stable = next == state;
        state = next;
        if stable {
            converged = true;
            break;
        }
    }
    Fixpoint {
        state,
        iterations,
        converged,
    }
}

/// A forward dataflow fixpoint over an explicit control-flow graph given
/// by its predecessor adjacency. `preds[n]` lists the node indices whose
/// **out**-state flows into node `n`; `preds.len()` is the node count and
/// nodes are `0..preds.len()`. Returns the converged **out**-state of every
/// node (index = node id): `out[n] = transfer(n, in[n])`, where the
/// in-state is `entry` for a node with no predecessors, else
/// `meet(&[out[p] for p in preds[n]])`.
///
/// The reusable shape for a flow-sensitive analysis: rather than
/// re-implementing the forward walk, the branch join, and the loop
/// convergence by hand, the caller expresses its CFG as predecessor lists
/// and supplies three pieces of policy — the `entry` in-state, the `meet`
/// that joins several predecessor out-states at a merge, and the per-node
/// `transfer`. The kernel owns the solve.
///
/// # Method
/// Chaotic (Jacobi) round iteration on top of [`iterate_to_fixpoint`]: each
/// round recomputes every node's out-state from the *previous* round's
/// out-states (so the result is independent of node numbering) until a
/// round changes nothing or `max_iters` rounds elapse. `init` seeds every
/// node's out-state for round zero — the lattice bottom (the most
/// optimistic state), so successive rounds only widen toward the fixpoint.
///
/// # Contract
/// `meet` and `transfer` SHOULD be monotone in the lattice for the result
/// to be well-defined and order-independent, and `init` SHOULD be the
/// lattice bottom. Termination is *structural* (the round cap), so a
/// non-monotone caller still returns — merely at a state that depends on
/// the round count. Hitting `max_iters` without convergence is sound: the
/// caller receives the last full-round widening (every node consistent with
/// the prior round), never a half-updated state. `meet` is never called
/// with an empty slice (a no-predecessor node takes `entry` directly).
///
/// A monotone lattice of height `h` converges within `h + 1` rounds, so
/// `max_iters` need only exceed the lattice height; for a per-key map
/// lattice over `k` slots each of height `d`, that is `k * d + 1`.
pub fn forward_dataflow<S, M, T>(
    preds: &[Vec<usize>],
    entry: S,
    init: S,
    meet: M,
    transfer: T,
    max_iters: u32,
) -> Vec<S>
where
    S: Clone + PartialEq,
    M: Fn(&[S]) -> S,
    T: Fn(usize, &S) -> S,
{
    let n = preds.len();
    let seed = vec![init; n];
    let round = |cur: &Vec<S>| -> Vec<S> {
        (0..n)
            .map(|node| {
                let in_state = if preds[node].is_empty() {
                    entry.clone()
                } else {
                    let pred_outs: Vec<S> = preds[node].iter().map(|&p| cur[p].clone()).collect();
                    meet(&pred_outs)
                };
                transfer(node, &in_state)
            })
            .collect()
    };
    iterate_to_fixpoint(seed, max_iters, round).state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_candidates_yield_empty_set() {
        let out = grow_fixpoint(&[], |_, _| true);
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
        let out = propagate(std::iter::empty(), |_n| {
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

    // A `max`-lattice (bottom = 0, meet = max of predecessors) is the toy
    // lattice for the `forward_dataflow` tests: monotone, finite height,
    // easy to hand-compute.
    fn max_meet(preds: &[u32]) -> u32 {
        preds.iter().copied().max().unwrap_or(0)
    }

    #[test]
    fn forward_dataflow_propagates_along_a_linear_chain() {
        // 0→1→2→3, each node adds 1 to its in-state. Entry into node 0 is 0.
        let preds = vec![vec![], vec![0], vec![1], vec![2]];
        let out = forward_dataflow(&preds, 0u32, 0u32, max_meet, |_n, &i| i + 1, 16);
        assert_eq!(out, vec![1, 2, 3, 4]);
    }

    #[test]
    fn forward_dataflow_meets_branches_at_a_merge() {
        // Diamond 0→{1,2}→3. Node 1 adds 10, node 2 adds 20; the merge node 3
        // meets max(out[1], out[2]) = 20 then adds 1. Confirms `meet`
        // combines several predecessor out-states.
        let preds = vec![vec![], vec![0], vec![0], vec![1, 2]];
        let out = forward_dataflow(
            &preds,
            0u32,
            0u32,
            max_meet,
            |n, &i| match n {
                1 => i + 10,
                2 => i + 20,
                3 => i + 1,
                _ => i,
            },
            16,
        );
        assert_eq!(out, vec![0, 10, 20, 21]);
    }

    #[test]
    fn forward_dataflow_converges_over_a_back_edge() {
        // A loop: 0→1, 1→2, 2→1 (back edge). Node 1 = min(in+1, 5) clamps the
        // lattice to finite height; node 2 forwards node 1. The back edge
        // forces the fixpoint iteration — it converges to the clamp.
        let preds = vec![vec![], vec![0, 2], vec![1]];
        let out = forward_dataflow(
            &preds,
            0u32,
            0u32,
            max_meet,
            |n, &i| match n {
                1 => (i + 1).min(5),
                2 => i,
                _ => i,
            },
            64,
        );
        assert_eq!(out, vec![0, 5, 5]);
    }

    #[test]
    fn forward_dataflow_hitting_the_cap_returns_the_last_full_round() {
        // An unclamped counter over the same back edge never converges; the
        // round cap must return a deterministic last-round widening (every
        // node consistent with the prior round), never a half-updated state.
        let preds = vec![vec![], vec![0, 2], vec![1]];
        let out = forward_dataflow(
            &preds,
            0u32,
            0u32,
            max_meet,
            |n, &i| match n {
                1 => i + 1,
                2 => i,
                _ => i,
            },
            4,
        );
        assert_eq!(out, vec![0, 2, 2]);
    }

    #[test]
    fn forward_dataflow_seeds_every_no_predecessor_node_with_entry() {
        // Two disconnected entry nodes (0 and 1, both no preds) each take the
        // entry state; node 2 (pred 1) flows from node 1. Entry = 7.
        let preds = vec![vec![], vec![], vec![1]];
        let out = forward_dataflow(&preds, 7u32, 0u32, max_meet, |_n, &i| i, 8);
        assert_eq!(out, vec![7, 7, 7]);
    }

    #[test]
    fn forward_dataflow_empty_graph_yields_empty_vec() {
        let out = forward_dataflow(&[], 0u32, 0u32, max_meet, |_n, &i| i, 8);
        assert!(out.is_empty());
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
    fn prop_forward_dataflow_over_a_structured_lattice_converges() {
        // A per-node reaching-set lattice (`HashSet<u32>` under union) over a
        // 3-node loop — exercises the solver on a NON-u32 structured state and
        // proves back-edge convergence, the shape a real analysis rides.
        // 0 → 1 → 2 → 1 (back edge); entry injects {0} at node 0.
        let preds = vec![vec![], vec![0usize, 2], vec![1]];
        let meet = |states: &[HashSet<u32>]| {
            let mut acc = HashSet::new();
            for s in states {
                acc.extend(s.iter().copied());
            }
            acc
        };
        let transfer = |n: usize, incoming: &HashSet<u32>| {
            let mut s = incoming.clone();
            s.insert(n as u32); // each node generates its own id
            s
        };
        let out = forward_dataflow(
            &preds,
            HashSet::from([0u32]), // entry fact for no-pred nodes
            HashSet::new(),        // per-node init = ⊥
            meet,
            transfer,
            32,
        );
        // Node 2 sees {0,1,2}; the loop header 1 also sees all three at fixpoint.
        assert_eq!(out[1], HashSet::from([0, 1, 2]));
        assert_eq!(out[2], HashSet::from([0, 1, 2]));
    }
}
