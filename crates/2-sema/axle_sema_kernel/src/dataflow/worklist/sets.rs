//! Set-growth fixpoints whose termination and cost do not depend on the
//! caller's discipline.
//!
//! # Role
//!
//! Two shapes recur: a taint that flows along edges, and a membership predicate
//! over a whole set. The unbounded spellings of both make the caller responsible
//! for something the engine could own — [`propagate_bounded`] takes the universe
//! so an invented id cannot extend the frontier, and [`grow_worklist`] takes the
//! dependency edges so a candidate is re-tested when something it rests on
//! enters, instead of every candidate being re-tested every round.
//!
//! Language-agnostic (L0, R-09): ids are bare `u32`, the relations are closures.

use std::collections::{HashMap, HashSet, VecDeque};

/// Reachability from `seeds` over a **bounded** universe: the ids are
/// `0..universe`, and anything `successors` yields outside that range is
/// dropped rather than followed.
///
/// Returns a mask of length `universe`; `mask[i]` is `true` when `i` is
/// reachable from a seed.
///
/// # Termination
/// Each id is enqueued at most once, so `successors` is called at most
/// `universe` times and the whole run is `O(universe + edges)` — whatever
/// `successors` returns. An unbounded propagation, by contrast, runs forever
/// against a relation that keeps minting fresh ids, and no caller-side
/// discipline is visible from inside the engine.
///
/// # Which way dropping an id runs
/// An out-of-universe id names nothing the caller can act on, so dropping it can
/// only make the result **smaller**. For a taint whose purpose is to reject
/// (`may_throw`, "is on a call cycle"), a smaller set is the anti-conservative
/// direction: it protects against a runaway propagation, not against a caller
/// that mis-numbered its graph. Building the universe to cover every id the
/// relation can name stays the caller's job.
pub fn propagate_bounded<F, I>(
    universe: usize,
    seeds: impl IntoIterator<Item = u32>,
    mut successors: F,
) -> Vec<bool>
where
    F: FnMut(u32) -> I,
    I: IntoIterator<Item = u32>,
{
    /// Mark `id` and enqueue it, unless it is already marked or names nothing.
    fn admit(id: u32, mask: &mut [bool], work: &mut VecDeque<u32>) {
        match mask.get_mut(id as usize) {
            Some(slot) if !*slot => {
                *slot = true;
                work.push_back(id);
            }
            _ => {}
        }
    }

    let mut mask = vec![false; universe];
    let mut work: VecDeque<u32> = VecDeque::new();
    for s in seeds {
        admit(s, &mut mask, &mut work);
    }
    while let Some(n) = work.pop_front() {
        for m in successors(n) {
            admit(m, &mut mask, &mut work);
        }
    }
    mask
}

/// The least set of `candidates` closed under `admits`, driven by the
/// dependency edges the caller declares instead of by rescanning.
///
/// `depends_on(c)` names the candidates whose membership `admits(c, ..)` can
/// look at. When one of them enters the set, `c` is re-tested; otherwise it is
/// not. Each candidate enters at most once and each dependency edge triggers at
/// most one re-test, so `admits` is called `O(candidates + edges)` times against
/// the `O(candidates²)` of a rescanning loop — and `admits` is typically the
/// expensive part, since it is where the caller inspects its own structure.
///
/// # Which way an under-declared dependency runs
/// A candidate whose `depends_on` omits an edge is never re-tested when that
/// edge's target enters, so it can be left **out** of the set that a rescanning
/// loop would have included. For a taint that exists to reject, that is the
/// anti-conservative direction. `depends_on` must therefore over-declare:
/// naming a candidate that is not really depended on costs one wasted re-test,
/// naming one too few costs a fact.
pub fn grow_worklist<D, A, I>(candidates: &[u32], depends_on: D, mut admits: A) -> HashSet<u32>
where
    D: Fn(u32) -> I,
    I: IntoIterator<Item = u32>,
    A: FnMut(u32, &HashSet<u32>) -> bool,
{
    // Reverse the declared dependencies once: "who must be re-tested when `d`
    // enters" is the direction the worklist reads, and deriving it per insertion
    // would restore the quadratic scan this exists to remove.
    let mut dependents: HashMap<u32, Vec<u32>> = HashMap::new();
    for &c in candidates {
        for d in depends_on(c) {
            dependents.entry(d).or_default().push(c);
        }
    }

    let mut set: HashSet<u32> = HashSet::new();
    let mut work: VecDeque<u32> = candidates.iter().copied().collect();
    while let Some(c) = work.pop_front() {
        if set.contains(&c) || !admits(c, &set) {
            continue;
        }
        set.insert(c);
        for &dep in dependents.get(&c).into_iter().flatten() {
            if !set.contains(&dep) {
                work.push_back(dep);
            }
        }
    }
    set
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// Every directed graph on `N` nodes, as a successor adjacency. The engines
    /// here are graph algorithms, and a graph algorithm that is right on the
    /// shapes someone thought to draw is not yet known to be right.
    fn all_digraphs<const N: usize>() -> impl Iterator<Item = Vec<Vec<u32>>> {
        let edges: Vec<(usize, u32)> = (0..N)
            .flat_map(|i| (0..N).map(move |j| (i, j as u32)))
            .collect();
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

    /// Reachability by repeated rescanning — the obvious, quadratic answer the
    /// worklist exists to compute faster. It has no worklist to get wrong, so a
    /// disagreement is the worklist's.
    fn reachable_oracle(succ: &[Vec<u32>], seeds: &[u32]) -> Vec<bool> {
        let mut mask = vec![false; succ.len()];
        for &s in seeds {
            if let Some(slot) = mask.get_mut(s as usize) {
                *slot = true;
            }
        }
        loop {
            let mut grew = false;
            for (i, outs) in succ.iter().enumerate() {
                if !mask[i] {
                    continue;
                }
                for &m in outs {
                    match mask.get_mut(m as usize) {
                        Some(slot) if !*slot => {
                            *slot = true;
                            grew = true;
                        }
                        _ => {}
                    }
                }
            }
            if !grew {
                return mask;
            }
        }
    }

    #[test]
    fn test_propagate_bounded_over_every_three_node_digraph_matches_the_rescanning_oracle() {
        for succ in all_digraphs::<3>() {
            for seed_mask in 0u32..8 {
                let seeds: Vec<u32> = (0..3u32).filter(|i| seed_mask & (1 << i) != 0).collect();
                let got = propagate_bounded(3, seeds.iter().copied(), |n| {
                    succ.get(n as usize).cloned().unwrap_or_default()
                });
                assert_eq!(
                    got,
                    reachable_oracle(&succ, &seeds),
                    "propagate_bounded disagrees on succ={succ:?} seeds={seeds:?}"
                );
            }
        }
    }

    #[test]
    fn test_propagate_bounded_visits_each_id_at_most_once_however_many_edges_reach_it() {
        // The `O(universe + edges)` claim rests on the mark-on-admit: a node
        // pushed twice would re-expand its whole subtree, and on a graph where
        // everything points at everything that is the difference between linear
        // and quadratic. A dense graph is where a missing mark shows.
        let calls = RefCell::new(Vec::new());
        let mask = propagate_bounded(6, [0u32, 0, 0], |n| {
            calls.borrow_mut().push(n);
            (0..6u32).collect::<Vec<_>>()
        });
        assert!(
            mask.iter().all(|&b| b),
            "a complete graph reaches every node"
        );
        let mut seen = calls.borrow().clone();
        seen.sort_unstable();
        let deduped = {
            let mut d = seen.clone();
            d.dedup();
            d
        };
        assert_eq!(seen, deduped, "a node was expanded twice: {seen:?}");
        assert_eq!(
            seen.len(),
            6,
            "every reachable node is expanded exactly once"
        );
    }

    #[test]
    fn test_propagate_bounded_terminates_on_a_relation_that_only_ever_names_fresh_ids() {
        // The whole reason the universe is a parameter. An unbounded propagation
        // against this relation runs forever, and no discipline on the caller's
        // side is visible from inside the engine.
        let mask = propagate_bounded(4, [0u32], |n| [n + 1, n + 7, u32::MAX - n]);
        assert_eq!(mask, vec![true, true, true, true]);
    }

    #[test]
    fn test_propagate_bounded_drops_a_seed_outside_the_universe_instead_of_indexing_it() {
        // A seed the caller mis-numbered names nothing. Dropping it shrinks the
        // result, which is the anti-conservative direction for a rejecting
        // taint — but it is the caller's numbering that must cover the graph,
        // and panicking here would turn a caller's bug into a compiler crash.
        assert_eq!(
            propagate_bounded(2, [5u32, 0], |_| Vec::new()),
            vec![true, false]
        );
        assert_eq!(
            propagate_bounded(0, [0u32], |_| Vec::new()),
            Vec::<bool>::new()
        );
        assert_eq!(
            propagate_bounded(2, [], |_: u32| vec![0u32]),
            vec![false, false]
        );
    }

    #[test]
    fn test_propagate_bounded_follows_a_self_loop_without_re_expanding_it() {
        let mut expansions = 0;
        let mask = propagate_bounded(2, [0u32], |n| {
            expansions += 1;
            vec![n]
        });
        assert_eq!(mask, vec![true, false]);
        assert_eq!(
            expansions, 1,
            "a self loop must not re-enqueue its own node"
        );
    }

    /// The rescanning oracle for [`grow_worklist`]: re-test every candidate
    /// until a whole round adds nothing. Ignores the declared dependency edges
    /// entirely, which is exactly what makes it an oracle for them.
    fn grow_oracle(
        candidates: &[u32],
        admits: &dyn Fn(u32, &HashSet<u32>) -> bool,
    ) -> HashSet<u32> {
        let mut set = HashSet::new();
        loop {
            let mut grew = false;
            for &c in candidates {
                if !set.contains(&c) && admits(c, &set) {
                    set.insert(c);
                    grew = true;
                }
            }
            if !grew {
                return set;
            }
        }
    }

    #[test]
    fn test_grow_worklist_over_every_three_node_dependency_graph_matches_the_rescanning_oracle() {
        // `admits(c, set)` here is "some declared dependency of `c` is already
        // in the set, or `c` is a seed" — a monotone predicate whose least
        // fixpoint the two engines must agree on, over every graph including
        // the cyclic ones a chain-shaped test never builds.
        let candidates = [0u32, 1, 2];
        for succ in all_digraphs::<3>() {
            for seed_mask in 0u32..8 {
                let deps = |c: u32| succ.get(c as usize).cloned().unwrap_or_default();
                let admits = |c: u32, set: &HashSet<u32>| {
                    seed_mask & (1 << c) != 0 || deps(c).iter().any(|d| set.contains(d))
                };
                let got = grow_worklist(&candidates, deps, admits);
                assert_eq!(
                    got,
                    grow_oracle(&candidates, &admits),
                    "grow_worklist disagrees on deps={succ:?} seeds={seed_mask:b}"
                );
            }
        }
    }

    #[test]
    fn test_grow_worklist_returns_the_same_set_whatever_order_the_candidates_arrive_in() {
        // A least fixpoint does not depend on the order it is computed in. If it
        // did, the answer would depend on how the caller happened to collect its
        // candidates — which is a fact that changes under an unrelated refactor
        // and takes a diagnostic with it.
        let deps = |c: u32| match c {
            1 => vec![0u32],
            2 => vec![1],
            3 => vec![2, 4],
            _ => vec![],
        };
        let admits = |c: u32, set: &HashSet<u32>| c == 0 || deps(c).iter().any(|d| set.contains(d));
        let expected: HashSet<u32> = [0u32, 1, 2, 3].into_iter().collect();
        for order in [
            vec![0u32, 1, 2, 3, 4],
            vec![4u32, 3, 2, 1, 0],
            vec![3u32, 1, 4, 0, 2],
            vec![2u32, 0, 3, 4, 1],
        ] {
            assert_eq!(
                grow_worklist(&order, deps, admits),
                expected,
                "the fixpoint moved with the candidate order {order:?}"
            );
        }
    }

    #[test]
    fn test_grow_worklist_admits_a_duplicated_candidate_exactly_once() {
        // A caller that collects its candidates without deduplicating must get
        // the same set, and must not pay for the duplicate: a second insertion
        // would re-push every dependent and, on a cycle, do it forever.
        let tests = RefCell::new(0u32);
        let set = grow_worklist(
            &[0u32, 0, 1, 1, 0],
            |c| if c == 1 { vec![0u32] } else { vec![] },
            |c, s| {
                *tests.borrow_mut() += 1;
                c == 0 || s.contains(&0)
            },
        );
        assert_eq!(set, [0u32, 1].into_iter().collect::<HashSet<_>>());
        assert!(
            *tests.borrow() <= 8,
            "a duplicated candidate multiplied the re-tests: {}",
            tests.borrow()
        );
    }

    #[test]
    fn test_grow_worklist_on_a_dependency_cycle_settles_instead_of_re_testing_forever() {
        // Two candidates each declaring the other as a dependency: every
        // insertion re-pushes the other one. Termination rests on the
        // `set.contains` guard before the re-push, not on the graph being
        // acyclic — a caller's dependency graph routinely has cycles.
        let deps = |c: u32| vec![1 - c];
        let admits = |_: u32, _: &HashSet<u32>| true;
        assert_eq!(
            grow_worklist(&[0u32, 1], deps, admits),
            [0u32, 1].into_iter().collect::<HashSet<_>>()
        );
    }

    #[test]
    fn test_grow_worklist_that_admits_nothing_never_grows_and_never_re_tests() {
        // The error case: a predicate that refuses everything must yield ⊥ and
        // must not spin. A worklist that re-pushed on a *refusal* rather than on
        // an insertion would loop here.
        let tests = RefCell::new(0u32);
        let set = grow_worklist(
            &[0u32, 1, 2],
            |_| vec![0u32, 1, 2],
            |_, _| {
                *tests.borrow_mut() += 1;
                false
            },
        );
        assert!(set.is_empty());
        assert_eq!(
            *tests.borrow(),
            3,
            "each candidate is tested once and dropped"
        );
    }

    #[test]
    fn test_grow_worklist_with_an_undeclared_dependency_can_lose_an_element() {
        // Which way the omission runs, stated as a test rather than as prose: a
        // candidate whose `depends_on` omits an edge is never re-tested when
        // that edge's target enters, so it is left OUT of a set a rescanning
        // loop would have included. For a taint that exists to reject, that is
        // the anti-conservative direction — over-declare.
        let candidates = [1u32, 0];
        let admits = |c: u32, set: &HashSet<u32>| c == 0 || set.contains(&0);
        let honest = grow_worklist(
            &candidates,
            |c| if c == 1 { vec![0u32] } else { vec![] },
            admits,
        );
        let silent = grow_worklist(&candidates, |_| Vec::<u32>::new(), admits);
        assert_eq!(honest, [0u32, 1].into_iter().collect::<HashSet<_>>());
        assert_eq!(silent, [0u32].into_iter().collect::<HashSet<_>>());
        assert_eq!(honest, grow_oracle(&candidates, &admits));
    }
}
