//! Graph reachability **whose visit order is part of the answer**.
//!
//! [`super::propagate`] returns a [`HashSet`] — the right shape for a
//! membership test, the wrong one when the caller resolves a conflict by "first
//! one wins".
//!
//! The order is then the answer, and a set replaces a decision with
//! whatever the hash iteration yields: the same source compiles to a different
//! program depending on hash seeding. Two entry points, so a caller picks the
//! one whose contract it can state.
//!
//! - [`Order::Depth`] takes the last-named successor first (LIFO) — "most
//!   recently declared wins".
//! - [`Order::Breadth`] visits by distance from the seeds (FIFO) — "nearest
//!   declaration wins".
//!
//! **The first seed is visited first under either order.** The rest differ:
//! `Breadth` claims every seed before anything below them, so seed priority
//! survives any graph. `Depth` visits a later seed where the dive reaches it —
//! seeds `[0, 1]` with `0 → 2 → 1` yield `[0, 2, 1]`. A caller whose seeds
//! carry a priority wants `Breadth`.
//!
//! **Every node is yielded once**, on its first visit, so a diamond does not
//! duplicate and a cycle terminates.
//!
//! Language-agnostic (L0, R-09): a node is anything the caller can clone, hash
//! and compare.

use std::collections::{HashSet, VecDeque};
use std::hash::Hash;

/// Which successor a walk takes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Last-named successor first (LIFO). "Most recently declared wins."
    Depth,
    /// Nearest first (FIFO). "Closest declaration wins."
    Breadth,
}

/// Walk the graph from `seeds`, yielding every reachable node **once**, in
/// visit order.
///
/// `successors(n)` supplies `n`'s out-edges in the caller's own order, and
/// both walks honour it: `Depth` reaches the last-named successor first,
/// `Breadth` the first-named.
///
/// The two are separate walks rather than one container with two ends,
/// because they differ in **when a node is claimed** — on pop for depth, on
/// push for breadth — and that is not a detail of bookkeeping. Claiming on
/// push under a stack yields a breadth-first order wearing a depth-first
/// name, and a caller reading "most recently declared wins" off it gets the
/// wrong winner.
///
/// The seeds are included in the result — a seed is reachable from itself, and
/// a caller resolving "first wins" almost always means a seed to win over
/// anything below it.
///
/// # Examples
/// ```
/// use axle_sema_kernel::dataflow::{walk_ordered, Order};
///
/// // A diamond: 0 → {1, 2}, both → 3.
/// let succ = |n: u32| match n {
///     0 => vec![1, 2],
///     1 | 2 => vec![3],
///     _ => vec![],
/// };
///
/// // Breadth: 1 and 2 before 3, and 1 before 2 (declaration order).
/// assert_eq!(walk_ordered([0], Order::Breadth, succ), vec![0, 1, 2, 3]);
///
/// // Depth: the last-named successor is taken first.
/// assert_eq!(walk_ordered([0], Order::Depth, succ), vec![0, 2, 3, 1]);
/// ```
pub fn walk_ordered<N, F, I>(
    seeds: impl IntoIterator<Item = N>,
    order: Order,
    successors: F,
) -> Vec<N>
where
    N: Clone + Eq + Hash,
    F: FnMut(N) -> I,
    I: IntoIterator<Item = N>,
{
    match order {
        Order::Depth => depth_first(seeds, successors),
        Order::Breadth => breadth_first(seeds, successors),
    }
}

/// Depth-first: follow one successor all the way down before taking the next.
///
/// **A node is claimed when it is popped, not when it is pushed.** That is the
/// whole difference between this and a queue walk, and getting it wrong does
/// not produce a slightly different order — it produces a *breadth-first* one
/// wearing a depth-first name. A node reachable from a late successor would be
/// pinned at the shallow position where it was first pushed, so "the last named
/// successor wins" would answer with a node the deep walk never got to.
///
/// The cost is that a node can sit on the stack more than once; the `seen`
/// check on pop is what makes the walk linear anyway, since only the first pop
/// does any work.
fn depth_first<N, F, I>(seeds: impl IntoIterator<Item = N>, mut successors: F) -> Vec<N>
where
    N: Clone + Eq + Hash,
    F: FnMut(N) -> I,
    I: IntoIterator<Item = N>,
{
    let mut seen: HashSet<N> = HashSet::new();
    let mut out: Vec<N> = Vec::new();
    // Reversed on the way in so the first seed is the first popped: the caller's
    // order is a priority, and a stack would otherwise invert it.
    let mut stack: Vec<N> = seeds.into_iter().collect();
    stack.reverse();

    while let Some(node) = stack.pop() {
        if !seen.insert(node.clone()) {
            continue;
        }
        out.push(node.clone());
        // Pushed in the caller's order, so the *last* named successor is on
        // top and is taken first.
        stack.extend(successors(node));
    }
    out
}

/// Breadth-first: every node at distance `d` before any at `d + 1`.
///
/// Here claiming on push is correct *and* necessary: the first time a node is
/// enqueued is along a shortest path, so its position is already final. Waiting
/// until pop would let the same node queue several times and answer with a
/// later distance than the one it has.
fn breadth_first<N, F, I>(seeds: impl IntoIterator<Item = N>, mut successors: F) -> Vec<N>
where
    N: Clone + Eq + Hash,
    F: FnMut(N) -> I,
    I: IntoIterator<Item = N>,
{
    let mut seen: HashSet<N> = HashSet::new();
    let mut out: Vec<N> = Vec::new();
    let mut queue: VecDeque<N> = VecDeque::new();

    for s in seeds {
        if seen.insert(s.clone()) {
            queue.push_back(s);
        }
    }
    while let Some(node) = queue.pop_front() {
        out.push(node.clone());
        for m in successors(node) {
            if seen.insert(m.clone()) {
                queue.push_back(m);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diamond(n: u32) -> Vec<u32> {
        match n {
            0 => vec![1, 2],
            1 | 2 => vec![3],
            _ => vec![],
        }
    }

    #[test]
    fn test_walk_ordered_breadth_visits_by_increasing_distance() {
        assert_eq!(walk_ordered([0], Order::Breadth, diamond), vec![0, 1, 2, 3]);
    }

    #[test]
    fn test_walk_ordered_depth_takes_the_last_named_successor_first() {
        assert_eq!(walk_ordered([0], Order::Depth, diamond), vec![0, 2, 3, 1]);
    }

    /// The property the whole module exists for: a node reachable by two paths
    /// is yielded **once**, at its first visit — so "first wins" is decided by
    /// the order, not by which path happened to be walked last.
    #[test]
    fn test_walk_ordered_yields_a_join_node_once_at_its_first_visit() {
        let out = walk_ordered([0], Order::Breadth, diamond);
        assert_eq!(out.iter().filter(|&&n| n == 3).count(), 1);
        assert_eq!(out.last(), Some(&3), "the join is reached after both arms");
    }

    #[test]
    fn test_walk_ordered_over_a_cycle_terminates() {
        let out = walk_ordered([0u32], Order::Breadth, |n| vec![(n + 1) % 3]);
        assert_eq!(out, vec![0, 1, 2]);
    }

    #[test]
    fn test_walk_ordered_keeps_the_seed_order_it_was_given() {
        let out = walk_ordered([5u32, 3, 9], Order::Breadth, |_| Vec::new());
        assert_eq!(out, vec![5, 3, 9]);
    }

    /// A seed reachable from another seed is still yielded at its seed
    /// position, not demoted to where the walk would have found it.
    #[test]
    fn test_walk_ordered_does_not_demote_a_seed_reachable_from_another() {
        let out = walk_ordered([0u32, 1], Order::Breadth, |n| {
            if n == 0 {
                vec![1]
            } else {
                vec![]
            }
        });
        assert_eq!(out, vec![0, 1]);
    }

    #[test]
    fn test_walk_ordered_with_no_seeds_yields_nothing() {
        assert!(walk_ordered(Vec::<u32>::new(), Order::Depth, |_| Vec::new()).is_empty());
    }

    #[test]
    fn test_walk_ordered_ignores_a_repeated_seed() {
        let out = walk_ordered([7u32, 7, 7], Order::Breadth, |_| Vec::new());
        assert_eq!(out, vec![7]);
    }

    /// Nodes need not be integers: a pass that runs before ids exist walks the
    /// same way over names.
    #[test]
    fn test_walk_ordered_over_named_nodes() {
        let out = walk_ordered(["a".to_string()], Order::Breadth, |n: String| {
            match n.as_str() {
                "a" => vec!["b".to_string(), "c".to_string()],
                "b" => vec!["d".to_string()],
                _ => vec![],
            }
        });
        assert_eq!(out, vec!["a", "b", "c", "d"]);
    }

    /// `successors` is consulted once per node, which is what keeps the walk
    /// linear when the caller's step is a table lookup.
    #[test]
    fn test_walk_ordered_consults_each_node_once() {
        let mut calls = 0;
        let out = walk_ordered([0u32], Order::Breadth, |n| {
            calls += 1;
            diamond(n)
        });
        assert_eq!(out.len(), 4);
        assert_eq!(calls, 4);
    }

    /// The case a diamond cannot catch, and the one that decides whether this
    /// is a depth-first walk at all: a node reachable from a **late**
    /// successor must be reported where the deep walk reaches it, not pinned
    /// at the shallow position where it was first seen.
    ///
    /// Claiming on push instead of on pop answers `[0, 3, 4, 2, 1, 5]` here —
    /// `1` demoted behind `2` — which is a breadth-first order under a
    /// depth-first name, and hands "most recently declared wins" the wrong
    /// winner.
    #[test]
    fn test_walk_ordered_depth_follows_a_late_successor_all_the_way_down() {
        let succ = |n: u32| match n {
            0 => vec![1, 2, 3],
            3 => vec![1, 4],
            1 => vec![5],
            _ => vec![],
        };
        assert_eq!(
            walk_ordered([0], Order::Depth, succ),
            vec![0, 3, 4, 1, 5, 2]
        );
    }

    /// Seed order is a priority in **both** walks. A stack would invert it, so
    /// the depth walk reverses on the way in — the earlier guard only covered
    /// breadth, which is half of the claim the module doc makes.
    /// The half of the seed claim that is *not* symmetric between the two
    /// orders, and the reason the module doc names it: a later seed reachable
    /// from an earlier one is demoted under `Depth` to where the dive finds it.
    /// Written down because a caller reading "seeds keep their order" off the
    /// header and picking `Depth` would get the wrong winner.
    #[test]
    fn test_walk_ordered_depth_demotes_a_seed_its_predecessor_reaches() {
        let succ = |n: u32| match n {
            0 => vec![2],
            2 => vec![1],
            _ => vec![],
        };
        assert_eq!(walk_ordered([0, 1], Order::Depth, succ), vec![0, 2, 1]);
        assert_eq!(walk_ordered([0, 1], Order::Breadth, succ), vec![0, 1, 2]);
    }

    #[test]
    fn test_walk_ordered_keeps_the_seed_order_in_depth_too() {
        let out = walk_ordered([5u32, 3, 9], Order::Depth, |_| Vec::new());
        assert_eq!(out, vec![5, 3, 9]);
    }

    /// The two orders disagree, and that is the point of having both: on a
    /// chain hanging off a late successor, depth dives and breadth sweeps.
    #[test]
    fn test_walk_ordered_depth_and_breadth_disagree_on_the_same_graph() {
        let succ = |n: u32| match n {
            0 => vec![1, 2],
            2 => vec![3],
            _ => vec![],
        };
        assert_eq!(walk_ordered([0], Order::Depth, succ), vec![0, 2, 3, 1]);
        assert_eq!(walk_ordered([0], Order::Breadth, succ), vec![0, 1, 2, 3]);
    }

    #[test]
    fn test_walk_ordered_repeated_and_self_successors_are_yielded_once_under_both_orders() {
        let succ = |n: u32| match n {
            0 => vec![1, 1, 0],
            _ => vec![],
        };
        assert_eq!(walk_ordered([0], Order::Breadth, succ), vec![0, 1]);
        assert_eq!(walk_ordered([0], Order::Depth, succ), vec![0, 1]);
    }

    #[test]
    fn test_walk_ordered_a_long_chain_is_visited_end_to_end_under_both_orders() {
        const CHAIN_LEN: u32 = 64;
        let chain = |n: u32| {
            if n + 1 < CHAIN_LEN {
                vec![n + 1]
            } else {
                vec![]
            }
        };
        let expected: Vec<u32> = (0..CHAIN_LEN).collect();
        assert_eq!(walk_ordered([0], Order::Breadth, chain), expected);
        assert_eq!(walk_ordered([0], Order::Depth, chain), expected);
    }
}
