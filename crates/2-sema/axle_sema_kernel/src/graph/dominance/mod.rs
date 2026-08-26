//! The dominance oracle, whole: who dominates whom, where a dominated fact
//! stops holding, what always runs after a point, and which blocks form a loop.
//!
//! # Role
//!
//! [`DomTree`] answers the first question. The other three are what a
//! flow-sensitive analysis asks *next*, and each has one correct derivation
//! from the tree — so they live beside it rather than being re-derived, subtly
//! differently, by each consumer:
//!
//! - [`DomFrontier`] — the blocks a fact proven at `b` stops being guaranteed
//!   at. Where a merge undoes what a branch established.
//! - [`PostDomTree`] — "does `a` always run after `b`?", the question a cleanup
//!   or a drop placement is about. It is dominance on the reversed graph, and
//!   getting the reversal right (one virtual exit behind however many real ones)
//!   is exactly the part each consumer would get subtly wrong.
//! - [`LoopForest`] — the *body* of a loop, not just its header. A back-edge
//!   target says where a loop starts; nesting depth, hoisting and "does this run
//!   every iteration" all need to know which blocks are inside.
//!
//! # Irreducibility is reported, never absorbed
//!
//! A retreating edge whose target does not dominate its source belongs to no
//! natural loop: the region it closes has two entries, and treating it as a loop
//! would let an analysis assume a header every path through the region passes.
//! [`LoopForest::irreducible_edges`] hands those edges back, so a caller that
//! needs soundness can abandon the function instead of reasoning about a loop
//! that is not one.
//!
//! Language-agnostic (L0, R-09): predecessor lists of bare `usize`, block ids as
//! [`BlockId`]. Nothing here names an Axle type.

pub mod frontier;
pub mod loops;
pub mod post;

pub use frontier::DomFrontier;
pub use loops::{LoopForest, NaturalLoop};
pub use post::PostDomTree;

/// Re-exported so the dominance queries are reachable from one module path.
pub use crate::graph::dominators::{BlockId, DomTree};

#[cfg(test)]
mod tests {
    use super::*;

    /// Every directed graph on `N` nodes, as a successor adjacency. The four
    /// answers this module re-exports are derived from one tree, and the way
    /// they break is by disagreeing with each other on a shape nobody drew.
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

    fn preds_of(succ: &[Vec<usize>]) -> Vec<Vec<usize>> {
        let mut preds = vec![Vec::new(); succ.len()];
        for (i, outs) in succ.iter().enumerate() {
            for &j in outs {
                preds[j].push(i);
            }
        }
        preds
    }

    fn b(i: usize) -> BlockId {
        BlockId(i as u32)
    }

    /// The blocks with no successor — what a caller means by "an exit" when it
    /// has not said otherwise.
    fn exits_of(succ: &[Vec<usize>]) -> Vec<BlockId> {
        (0..succ.len())
            .filter(|&i| succ[i].is_empty())
            .map(b)
            .collect()
    }

    #[test]
    fn test_the_four_oracles_agree_with_each_other_over_every_three_node_digraph() {
        check_cross_consistency::<3>();
    }

    #[test]
    fn test_the_four_oracles_agree_with_each_other_over_every_four_node_digraph() {
        check_cross_consistency::<4>();
    }

    /// The consistency a consumer assumes when it asks one oracle a question
    /// and acts on another's answer. Each assertion below is a claim some pass
    /// makes silently: that a loop header dominates its body (so a fact proven
    /// at the header holds inside), that a frontier block is where a dominated
    /// fact stops, that nesting is containment (so hoisting out of an inner
    /// loop lands inside the outer one).
    fn check_cross_consistency<const N: usize>() {
        for succ in all_digraphs::<N>() {
            let preds = preds_of(&succ);
            let tree = DomTree::from_preds(&preds, b(0));
            let frontier = DomFrontier::of(&preds, &tree);
            let forest = LoopForest::of(&preds, &tree);

            for lp in forest.loops() {
                assert!(
                    lp.body.contains(&lp.header),
                    "a loop's body must contain its own header: {lp:?} in {succ:?}"
                );
                for &blk in &lp.body {
                    // Reachable only — see
                    // `test_a_loop_body_can_hold_a_block_the_header_does_not_dominate`
                    // for the one shape where the qualifier is load-bearing.
                    if !tree.reachable(blk) {
                        continue;
                    }
                    assert!(
                        tree.dominates(lp.header, blk),
                        "header {:?} does not dominate body block {blk:?} in {succ:?}",
                        lp.header
                    );
                }
                for &latch in &lp.latches {
                    assert!(
                        lp.body.contains(&latch),
                        "latch {latch:?} is outside its own loop body in {succ:?}"
                    );
                    assert!(
                        succ[latch.index()].contains(&lp.header.index()),
                        "latch {latch:?} has no edge back to {:?} in {succ:?}",
                        lp.header
                    );
                }
                if let Some(parent) = lp.parent {
                    let outer = &forest.loops()[parent];
                    for &blk in &lp.body {
                        assert!(
                            outer.body.contains(&blk),
                            "nested loop escapes its parent at {blk:?} in {succ:?}"
                        );
                    }
                }
            }

            // An irreducible edge closes no natural loop: that is what makes
            // reporting it back the alternative to pretending it is a header.
            for &(src, dst) in forest.irreducible_edges() {
                assert!(
                    !forest
                        .loops()
                        .iter()
                        .any(|lp| lp.latches.contains(&src) && lp.header == dst),
                    "the irreducible edge {src:?}->{dst:?} also closed a loop in {succ:?}"
                );
            }

            for i in 0..N {
                let blk = b(i);
                // `depth_of` and `innermost_containing` are two readings of one
                // index: a block inside no loop has depth 0, and one at depth 0
                // is inside no loop.
                assert_eq!(
                    forest.depth_of(blk) > 0,
                    forest.innermost_containing(blk).is_some(),
                    "depth and membership disagree at {blk:?} in {succ:?}"
                );
                if let Some(lp) = forest.innermost_containing(blk) {
                    assert!(
                        lp.body.contains(&blk),
                        "innermost_containing({blk:?}) named a loop without it in {succ:?}"
                    );
                }

                // A frontier block is where the fact stops: `blk` dominates one
                // of its predecessors, and does not strictly dominate it.
                for &f in frontier.of_block(blk) {
                    assert!(
                        preds[f.index()].iter().any(|&p| tree.dominates(blk, b(p))),
                        "{f:?} is on DF({blk:?}) with no dominated predecessor in {succ:?}"
                    );
                    assert!(
                        f == blk || !tree.dominates(blk, f),
                        "{f:?} is on DF({blk:?}) but strictly dominated by it in {succ:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_post_dominance_is_dominance_on_the_reversed_graph_with_one_virtual_exit() {
        // The reversal is the part the module doc says each consumer would get
        // subtly wrong, so it is checked against a reversal built independently:
        // a virtual node behind every real exit, then plain dominance from it.
        // Several exits is the case a single-exit test cannot distinguish.
        const N: usize = 4;
        for succ in all_digraphs::<N>() {
            let preds = preds_of(&succ);
            let exits = exits_of(&succ);
            let pdt = PostDomTree::from_preds(&preds, &exits);

            // In the reversed graph, the predecessors of `u` are the successors
            // of `u` in the original — plus the virtual root behind each exit.
            let mut rev_preds: Vec<Vec<usize>> = succ.to_vec();
            rev_preds.push(Vec::new());
            for e in &exits {
                rev_preds[e.index()].push(N);
            }
            let rev = DomTree::from_preds(&rev_preds, b(N));

            for i in 0..N {
                assert_eq!(
                    pdt.reaches_an_exit(b(i)),
                    rev.reachable(b(i)),
                    "reaches_an_exit disagrees with reverse reachability at {i} in {succ:?}"
                );
                for j in 0..N {
                    assert_eq!(
                        pdt.post_dominates(b(i), b(j)),
                        rev.dominates(b(i), b(j)),
                        "post_dominates({i}, {j}) disagrees with the reversed graph in {succ:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_iterated_frontier_is_closed_under_the_frontier_it_was_built_from() {
        // The φ-placement contract. A result that is not closed means a merge
        // where a definition needs a φ and none was placed — and the value read
        // there is whichever arm the block layout happened to leave live.
        const N: usize = 4;
        for succ in all_digraphs::<N>() {
            let preds = preds_of(&succ);
            let tree = DomTree::from_preds(&preds, b(0));
            let frontier = DomFrontier::of(&preds, &tree);
            for def_mask in 0u32..(1 << N) {
                let defs: Vec<BlockId> =
                    (0..N).filter(|i| def_mask & (1 << i) != 0).map(b).collect();
                let iterated = frontier.iterated(&defs);
                for d in &defs {
                    for f in frontier.of_block(*d) {
                        assert!(
                            iterated.contains(f),
                            "iterated({defs:?}) misses DF({d:?}) member {f:?} in {succ:?}"
                        );
                    }
                }
                for m in &iterated {
                    for f in frontier.of_block(*m) {
                        assert!(
                            iterated.contains(f),
                            "iterated({defs:?}) is not closed: {m:?} pulls in {f:?} in {succ:?}"
                        );
                    }
                }
                let mut sorted = iterated.clone();
                sorted.sort_by_key(|x| x.index());
                sorted.dedup();
                assert_eq!(sorted, iterated, "iterated returned duplicates in {succ:?}");
            }
        }
    }

    #[test]
    fn test_a_loop_body_can_hold_a_block_the_header_does_not_dominate() {
        // The sharp edge a consumer would otherwise meet as a wrong hoist. The
        // body is "the header plus everything that reaches a latch without
        // passing it", computed backwards over the predecessor lists — and a
        // predecessor that is unreachable from the entry reaches the latch just
        // as well. Here `1 → 2` with nothing reaching `1`: block 1 lands in the
        // loop `0 ← 2` closes, and the header does not dominate it.
        //
        // Kept as a pinned fact rather than filtered away: the filter is the
        // caller's, since only the caller knows whether its graph carries
        // unreachable blocks at all. `dominates` is the qualifier — anything
        // reasoning about what runs on every iteration must ask it, not assume
        // membership implies it.
        let succ = [vec![2usize], vec![2], vec![0]];
        let mut preds = vec![Vec::new(); 3];
        for (i, outs) in succ.iter().enumerate() {
            for &j in outs {
                preds[j].push(i);
            }
        }
        let tree = DomTree::from_preds(&preds, b(0));
        let forest = LoopForest::of(&preds, &tree);
        let lp = forest
            .loops()
            .first()
            .expect("the back edge 2 -> 0 closes one natural loop");
        assert_eq!(lp.header, b(0));
        assert_eq!(lp.latches, vec![b(2)]);
        assert_eq!(lp.body, vec![b(0), b(1), b(2)]);
        assert!(!tree.reachable(b(1)), "block 1 is entered by no path");
        assert!(!tree.dominates(lp.header, b(1)));
    }

    #[test]
    fn test_the_oracles_of_an_empty_graph_answer_nothing_rather_than_indexing_it() {
        // The error case every one of the four shares: no blocks at all. A
        // consumer reaches these on a function whose body sema rejected, and an
        // index into an empty table is a compiler crash where a `None` was the
        // answer.
        let preds: Vec<Vec<usize>> = Vec::new();
        let tree = DomTree::from_preds(&preds, b(0));
        let frontier = DomFrontier::of(&preds, &tree);
        let forest = LoopForest::of(&preds, &tree);
        let pdt = PostDomTree::from_preds(&preds, &[]);
        assert!(tree.entry().is_none());
        assert!(frontier.of_block(b(0)).is_empty());
        assert!(forest.loops().is_empty());
        assert!(forest.irreducible_edges().is_empty());
        assert_eq!(forest.depth_of(b(0)), 0);
        assert!(forest.innermost_containing(b(0)).is_none());
        assert!(pdt.ipdom(b(0)).is_none());
        assert!(!pdt.reaches_an_exit(b(0)));
        assert!(frontier.iterated(&[b(0), b(7)]).is_empty());
    }

    #[test]
    fn test_the_oracles_ignore_a_predecessor_naming_a_block_that_does_not_exist() {
        // A caller's numbering error must shrink the graph, not index past its
        // own tables. Every one of the four walks the same predecessor lists.
        let preds = vec![vec![], vec![0, 99], vec![1]];
        let tree = DomTree::from_preds(&preds, b(0));
        let frontier = DomFrontier::of(&preds, &tree);
        let forest = LoopForest::of(&preds, &tree);
        let pdt = PostDomTree::from_preds(&preds, &[b(2), b(42)]);
        assert!(tree.dominates(b(0), b(2)));
        assert!(frontier.of_block(b(1)).is_empty());
        assert!(forest.loops().is_empty());
        assert!(pdt.post_dominates(b(2), b(0)));
    }
}
