//! The dominance frontier — where a fact proven at one block stops being
//! guaranteed.
//!
//! # Role
//!
//! `b` dominates every block on its frontier's *predecessors*, but not the
//! frontier blocks themselves: control can reach them another way.
//!
//! So a fact established at `b` holds through everything `b` dominates and
//! lapses exactly at the frontier. That is where a merge undoes a branch's
//! knowledge, and — for a consumer building an SSA-shaped structure — where a φ
//! belongs.
//!
//! # Entry / exit invariants
//!
//! [`DomFrontier::of`] takes the tree **and** the predecessor lists it was
//! built from; passing a tree from a different graph is meaningless, and
//! requiring both makes the pairing visible at the call site.
//!
//! An unreachable block has an empty frontier: it dominates nothing and nothing
//! is guaranteed there.
//!
//! Cost is Cytron et al.'s: each edge walks up the tree only as far as the
//! merge's immediate dominator, so the whole build is `O(edges + |DF|)`.

use crate::graph::dominators::{BlockId, DomTree};

/// Per-block dominance frontiers, in ascending block order.
pub struct DomFrontier {
    df: Vec<Vec<BlockId>>,
}

impl DomFrontier {
    /// Build the frontiers of the graph `tree` was built over.
    ///
    /// Every incoming edge is walked, not only those of multi-predecessor
    /// merges.
    ///
    /// A single-predecessor block is immediately dominated by that
    /// predecessor, so its walk stops at once and costs nothing — except at the
    /// entry, whose immediate dominator is `None` and which a self-loop
    /// therefore does put on its own frontier. Skipping single-predecessor
    /// blocks would lose exactly that case.
    pub fn of(preds: &[Vec<usize>], tree: &DomTree) -> DomFrontier {
        let n = tree.block_count().min(preds.len());
        let mut df: Vec<Vec<BlockId>> = vec![Vec::new(); n];
        for (b, ps) in preds.iter().enumerate().take(n) {
            let merge = BlockId(b as u32);
            if !tree.reachable(merge) {
                continue;
            }
            let stop = tree.idom(merge);
            for &p in ps {
                let mut runner = BlockId(p as u32);
                // Climb from each incoming block toward the merge's immediate
                // dominator. Everything strictly below that point dominates this
                // predecessor but not the merge, which is precisely the "my fact
                // lapses here" relation. The chain ascends strictly and ends at
                // the root, so this terminates.
                loop {
                    if Some(runner) == stop || !tree.reachable(runner) {
                        break;
                    }
                    match df.get_mut(runner.index()) {
                        Some(list) => {
                            if !list.contains(&merge) {
                                list.push(merge);
                            }
                        }
                        None => break,
                    }
                    match tree.idom(runner) {
                        Some(next) => runner = next,
                        None => break,
                    }
                }
            }
        }
        for list in &mut df {
            list.sort_by_key(|x| x.0);
        }
        DomFrontier { df }
    }

    /// The frontier of `b` — the blocks where a fact proven at `b` lapses.
    pub fn of_block(&self, b: BlockId) -> &[BlockId] {
        self.df.get(b.index()).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The **iterated** frontier of a set of blocks: the closure of
    /// [`of_block`](Self::of_block) over the set. For a set of blocks that each
    /// establish some fact, this is every block where the combined knowledge
    /// lapses — the fixpoint a single frontier lookup does not give.
    ///
    /// Ascending order, deduplicated.
    pub fn iterated(&self, defs: &[BlockId]) -> Vec<BlockId> {
        let mut seen = vec![false; self.df.len()];
        let mut result: Vec<BlockId> = Vec::new();
        let mut work: Vec<BlockId> = defs.to_vec();
        while let Some(b) = work.pop() {
            for &f in self.of_block(b) {
                match seen.get_mut(f.index()) {
                    Some(slot) if !*slot => {
                        *slot = true;
                        result.push(f);
                        work.push(f);
                    }
                    _ => {}
                }
            }
        }
        result.sort_by_key(|x| x.0);
        result
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn b(i: u32) -> BlockId {
        BlockId(i)
    }

    #[test]
    fn test_of_a_diamond_puts_the_merge_on_both_arms_frontiers() {
        // 0 → {1, 2} → 3. A fact proven in either arm lapses at the merge.
        let preds = vec![vec![], vec![0], vec![0], vec![1, 2]];
        let tree = DomTree::from_preds(&preds, b(0));
        let df = DomFrontier::of(&preds, &tree);
        assert_eq!(df.of_block(b(1)), &[b(3)]);
        assert_eq!(df.of_block(b(2)), &[b(3)]);
        assert!(
            df.of_block(b(0)).is_empty(),
            "the head dominates everything, so nothing it proves lapses"
        );
        assert!(df.of_block(b(3)).is_empty());
    }

    #[test]
    fn test_of_a_loop_header_contains_itself() {
        // 0 → 1 → 2 → 1, 1 → 3. The header is its own frontier: a fact proven at
        // the header on the entry path is not guaranteed after the back edge.
        let preds = vec![vec![], vec![0, 2], vec![1], vec![1]];
        let tree = DomTree::from_preds(&preds, b(0));
        let df = DomFrontier::of(&preds, &tree);
        assert_eq!(df.of_block(b(1)), &[b(1)]);
        assert_eq!(df.of_block(b(2)), &[b(1)]);
    }

    #[test]
    fn test_of_a_straight_line_is_empty_everywhere() {
        let preds = vec![vec![], vec![0], vec![1]];
        let tree = DomTree::from_preds(&preds, b(0));
        let df = DomFrontier::of(&preds, &tree);
        for i in 0..3 {
            assert!(df.of_block(b(i)).is_empty(), "block {i} has no frontier");
        }
    }

    #[test]
    fn test_of_an_empty_graph_answers_nothing_for_any_block() {
        let tree = DomTree::from_preds(&[], b(0));
        let df = DomFrontier::of(&[], &tree);
        assert!(df.of_block(b(0)).is_empty());
        assert!(df.iterated(&[b(0)]).is_empty());
    }

    #[test]
    fn test_of_an_unreachable_merge_is_empty() {
        // 0 → 1; blocks 2 and 3 merge into 4, all unreachable from the entry.
        let preds = vec![vec![], vec![0], vec![], vec![], vec![2, 3]];
        let tree = DomTree::from_preds(&preds, b(0));
        let df = DomFrontier::of(&preds, &tree);
        for i in 0..5 {
            assert!(
                df.of_block(b(i)).is_empty(),
                "nothing is guaranteed in unreachable code, so nothing lapses"
            );
        }
    }

    #[test]
    fn test_iterated_closes_over_a_chain_of_merges() {
        // 0 → {1, 2} → 3 → {4, 5} → 6. The frontier of 1 is 3; the frontier of 3
        // is empty, so the closure adds nothing beyond it.
        let preds = vec![
            vec![],
            vec![0],
            vec![0],
            vec![1, 2],
            vec![3],
            vec![3],
            vec![4, 5],
        ];
        let tree = DomTree::from_preds(&preds, b(0));
        let df = DomFrontier::of(&preds, &tree);
        assert_eq!(df.iterated(&[b(1)]), vec![b(3)]);
        assert_eq!(df.iterated(&[b(1), b(4)]), vec![b(3), b(6)]);
        assert!(df.iterated(&[]).is_empty(), "no definitions, no lapse");
    }

    /// The definition, evaluated directly: `f` is on `a`'s frontier when `a`
    /// dominates some predecessor of `f` and does not **strictly** dominate `f`.
    fn oracle(preds: &[Vec<usize>], tree: &DomTree, a: BlockId, f: BlockId) -> bool {
        let strictly = a != f && tree.dominates(a, f);
        if strictly {
            return false;
        }
        preds
            .get(f.index())
            .into_iter()
            .flatten()
            .any(|&p| tree.dominates(a, BlockId(p as u32)) && tree.reachable(BlockId(p as u32)))
    }

    /// Enumerate every digraph on `N` nodes and cross-check the frontier
    /// against the definition applied point by point.
    fn check_against_oracle<const N: usize>() {
        let edges: Vec<(usize, usize)> = (0..N).flat_map(|i| (0..N).map(move |j| (i, j))).collect();
        let mut nonempty_frontiers = 0;
        let mut pairs_checked = 0;
        for mask in 0u32..(1 << edges.len()) {
            let mut preds = vec![Vec::new(); N];
            for (k, &(i, j)) in edges.iter().enumerate() {
                if mask & (1 << k) != 0 {
                    preds[j].push(i);
                }
            }
            let tree = DomTree::from_preds(&preds, b(0));
            let df = DomFrontier::of(&preds, &tree);
            for a in 0..N {
                let got: HashSet<u32> = df.of_block(b(a as u32)).iter().map(|x| x.0).collect();
                if !got.is_empty() {
                    nonempty_frontiers += 1;
                }
                for f in 0..N {
                    let want = tree.reachable(b(a as u32))
                        && tree.reachable(b(f as u32))
                        && oracle(&preds, &tree, b(a as u32), b(f as u32));
                    assert_eq!(
                        got.contains(&(f as u32)),
                        want,
                        "DF({a}) membership of {f} for preds={preds:?}"
                    );
                    pairs_checked += 1;
                }
            }
        }
        assert!(pairs_checked > 0, "the sweep checked at least one pair");
        assert!(
            nonempty_frontiers > 0,
            "at least one graph had a non-empty frontier, so the agreement is \
             not the agreement of two empty answers"
        );
    }

    #[test]
    fn prop_frontier_matches_the_definition_three_nodes() {
        check_against_oracle::<3>();
    }

    #[test]
    fn prop_frontier_matches_the_definition_four_nodes() {
        check_against_oracle::<4>();
    }

    /// The entry has no immediate dominator to stop the climb, so a self-loop
    /// on it is the one place the climb runs to the root and must still record
    /// the merge it started from.
    #[test]
    fn test_of_an_entry_with_a_self_loop_lies_on_its_own_frontier() {
        let preds = vec![vec![0]];
        let tree = DomTree::from_preds(&preds, b(0));
        let df = DomFrontier::of(&preds, &tree);
        assert_eq!(df.of_block(b(0)), &[b(0)]);
    }

    /// Each arm of a wide join climbs one step to the block all arms share and
    /// stops there, so the entry never receives the join on its frontier.
    #[test]
    fn test_a_join_of_a_thousand_arms_is_on_each_arms_frontier_and_not_the_entry() {
        const ARMS: usize = 1000;
        let join = ARMS + 1;
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); join + 1];
        for arm in 1..=ARMS {
            preds[arm].push(0);
            preds[join].push(arm);
        }
        let tree = DomTree::from_preds(&preds, b(0));
        let df = DomFrontier::of(&preds, &tree);
        assert_eq!(tree.idom(b(join as u32)), Some(b(0)));
        assert!(
            df.of_block(b(0)).is_empty(),
            "the climb stops at the join's idom"
        );
        for arm in 1..=ARMS {
            assert_eq!(df.of_block(b(arm as u32)), &[b(join as u32)]);
        }
    }

    /// A repeated edge is the same edge twice: the second copy climbs to a block
    /// whose frontier already lists the merge, so the entry must not appear twice.
    #[test]
    fn test_a_repeated_edge_does_not_repeat_a_frontier_entry() {
        let preds = vec![vec![], vec![0], vec![0], vec![1, 1, 2]];
        let tree = DomTree::from_preds(&preds, b(0));
        let df = DomFrontier::of(&preds, &tree);
        assert_eq!(df.of_block(b(1)), &[b(3)]);
        assert_eq!(df.of_block(b(2)), &[b(3)]);
    }
}
