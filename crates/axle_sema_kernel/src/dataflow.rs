//! Monotone fixpoint over integer node ids — the language-agnostic engine
//! under the call-graph classifications `axle_sema` repeats by hand
//! (`returns_owned_string`, `may_throw`, `returns_fresh`, …).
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
/// `admits` MUST be **monotone** in the set: once it returns `true` for a
/// node under some set `S`, it must keep returning `true` under every
/// superset of `S`. Monotonicity is what guarantees termination — the set
/// grows by at least one element each non-final round and is bounded by
/// `candidates`, so the loop runs at most `candidates.len()` rounds. A
/// non-monotone predicate may loop forever or converge to a set that
/// depends on iteration order; the caller owns that invariant.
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
}
