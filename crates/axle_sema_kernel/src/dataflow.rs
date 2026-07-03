//! Monotone fixpoint over integer node ids — the language-agnostic engine
//! under the call-graph classifications `axle_sema` repeats by hand
//! (`returns_owned_string` via [`grow_fixpoint`], `may_throw` via
//! [`propagate`], and any future whole-set / reachability taint of the same
//! shape).
//!
//! Each of those is the same shape: a set of nodes that only ever *grows*,
//! where a node joins once a monotone predicate holds of it under the set
//! built so far, iterated to a least fixpoint. The kernel owns the
//! iterate-until-stable loop; the caller supplies the candidate ids and
//! the predicate. Nothing here names an Axle type — the node ids are bare
//! `u32`, the predicate is the caller's closure — so it stays L0 (R-09).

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
}
