//! The finished graph — a CFG whose predecessor lists are in range **because
//! nothing else could have been written into them**.
//!
//! # Role
//!
//! [`BuiltCfg`] is what a [`StructuredBuilder`](super::StructuredBuilder) hands
//! to the engines downstream: the forward solvers in [`crate::dataflow`], the
//! dominance oracle in [`crate::graph::dominance`], and any query that walks
//! predecessors.
//!
//! # The invariant, and where it comes from
//!
//! Every node index in [`preds`](BuiltCfg::preds) is `< node_count()`. Not
//! because it was validated on the way out, but because the builder is the only
//! writer and it mints every id it stores: a caller never hands it a node
//! number, so there is no number to be wrong. The engines that dereference a
//! predecessor directly need exactly this, and taking a `BuiltCfg` is how they
//! state the requirement in the type instead of in a doc comment.
//!
//! Two further properties come from the same source, and both are load-bearing
//! for how the solvers read the graph:
//!
//! - **A node exists only if control reaches it.** The builder mints nothing
//!   from a dead frontier, so unreachable code contributes no node. That is what
//!   makes "a node with an empty predecessor list is the function entry" — the
//!   reading every forward solver applies — a fact rather than a convention.
//! - **Every cycle passes through a loop header.** The builder wires the only
//!   edges that can close a cycle (a latch, a `continue`) and both target a
//!   header it opened, so [`widen_at`](BuiltCfg::widen_at) covering the headers
//!   covers every cycle — the condition a widening fixpoint's termination rests
//!   on.
//!
//! Language-agnostic (L0, R-09): node ids are bare `usize` and the payload `N`
//! is a caller generic.

use std::collections::HashSet;

use crate::dataflow;
use crate::graph::dominators::{invert, BlockId, DomTree};

/// A finished control-flow graph: predecessor lists, per-node payloads, the
/// terminating nodes, and the loop headers — all index-aligned or expressed as
/// indices into the same node space.
pub struct BuiltCfg<N> {
    preds: Vec<Vec<usize>>,
    nodes: Vec<N>,
    exits: Vec<usize>,
    headers: Vec<usize>,
    seeds: Vec<usize>,
}

impl<N> BuiltCfg<N> {
    /// Assemble the finished graph. Only [`super::StructuredBuilder::finish`]
    /// calls this, which is what keeps the in-range invariant true: the parts
    /// come from a builder that minted every id in them.
    pub(super) fn new(
        preds: Vec<Vec<usize>>,
        nodes: Vec<N>,
        exits: Vec<usize>,
        headers: Vec<usize>,
        seeds: Vec<usize>,
    ) -> Self {
        BuiltCfg {
            preds,
            nodes,
            exits,
            headers,
            seeds,
        }
    }

    /// The predecessor lists, ready to feed a forward solver. Every id in them
    /// is `< node_count()`.
    pub fn preds(&self) -> &[Vec<usize>] {
        &self.preds
    }

    /// The per-node payloads, index-aligned with [`preds`](Self::preds).
    pub fn nodes(&self) -> &[N] {
        &self.nodes
    }

    /// Mutable payloads, for an analysis that annotates nodes after the shape
    /// is fixed. The slice cannot grow, so the alignment holds.
    pub fn nodes_mut(&mut self) -> &mut [N] {
        &mut self.nodes
    }

    /// The number of nodes.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// The number of predecessor edges, counted with multiplicity — the figure a
    /// worklist budget is derived from alongside [`node_count`](Self::node_count).
    pub fn edge_count(&self) -> usize {
        self.preds.iter().map(Vec::len).sum()
    }

    /// The entry node, or `None` for an empty graph. It is node 0: the first
    /// construct of the body is the first thing the builder pushes.
    pub fn entry(&self) -> Option<BlockId> {
        (!self.nodes.is_empty()).then_some(BlockId(0))
    }

    /// The terminating nodes — every `return` / `throw` and the body's
    /// fallthrough tail, in the order first recorded. A postcondition must hold
    /// at each.
    pub fn exits(&self) -> &[usize] {
        &self.exits
    }

    /// The loop headers, in the order their loops were opened.
    pub fn headers(&self) -> &[usize] {
        &self.headers
    }

    /// The nodes control enters the graph at — those minted from
    /// [`Frontier::entry`](super::Frontier::entry).
    ///
    /// # Why an empty predecessor list is not the same question
    ///
    /// A body whose first construct is a loop puts the header at the entry, and
    /// then the latch gives that header a predecessor. Reading "no predecessors"
    /// as "this is the entry" would drop the entry facts on that header the
    /// moment the loop is closed — the loop would be analysed as if only the
    /// back edge reached it, and every bound the code before the loop
    /// established would vanish. The builder knows which nodes control arrives
    /// at from outside, so it records them instead of leaving the shape to be
    /// inferred from an adjacency that does not carry it.
    pub fn seeds(&self) -> &[usize] {
        &self.seeds
    }

    /// The per-node mask of [`seeds`](Self::seeds), for a solver that tests it
    /// once per node.
    pub fn entry_seeded(&self) -> Vec<bool> {
        self.mask_of(&self.seeds)
    }

    /// The successor lists, materialised by transposing
    /// [`preds`](Self::preds).
    pub fn succ(&self) -> Vec<Vec<usize>> {
        invert(&self.preds, self.nodes.len())
    }

    /// Every node control can come from to arrive at `node`, itself included. A node the
    /// graph does not have is reached by itself alone.
    #[must_use]
    pub fn reaching(&self, node: usize) -> HashSet<usize> {
        dataflow::propagate([node], |at| {
            self.preds.get(at).into_iter().flatten().copied()
        })
    }

    /// The per-node mask that is `true` exactly at `members`.
    fn mask_of(&self, members: &[usize]) -> Vec<bool> {
        let mut mask = vec![false; self.nodes.len()];
        for &member in members {
            if let Some(slot) = mask.get_mut(member) {
                *slot = true;
            }
        }
        mask
    }

    /// The widening points, as the per-node mask a widening solver takes: the
    /// loop headers, and nothing else.
    ///
    /// Derived from the frames the builder opened rather than guessed from the
    /// edge numbering. The structural test "some predecessor is numbered at or
    /// above me" also flags a loop's exit join, because a `break` leaves from a
    /// body node the join was numbered before; widening there would only loosen
    /// (never invent) a fact, but it loosens one that had already converged.
    /// Knowing which nodes are headers costs nothing and gives up nothing.
    pub fn widen_at(&self) -> Vec<bool> {
        self.mask_of(&self.headers)
    }

    /// The dominator tree rooted at `entry`. Built on demand — a caller that
    /// queries dominance repeatedly holds the tree, it does not re-derive it.
    pub fn dominators(&self, entry: BlockId) -> DomTree {
        DomTree::from_preds(&self.preds, entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A three-node chain with a self-referential header, assembled directly so
    /// the accessors can be exercised apart from the builder.
    fn chain() -> BuiltCfg<&'static str> {
        BuiltCfg::new(
            vec![vec![], vec![0, 2], vec![1]],
            vec!["entry", "header", "body"],
            vec![2],
            vec![1],
            vec![0],
        )
    }

    #[test]
    fn test_succ_transposes_preds_including_the_latch_edge() {
        let g = chain();
        let succ = g.succ();
        assert_eq!(succ[0], vec![1]);
        assert_eq!(succ[1], vec![2]);
        assert_eq!(succ[2], vec![1], "the latch points back at the header");
    }

    #[test]
    fn test_widen_at_marks_the_header_and_only_the_header() {
        let g = chain();
        assert_eq!(g.widen_at(), vec![false, true, false]);
    }

    #[test]
    fn test_entry_seeded_marks_the_recorded_seeds_not_the_empty_predecessor_lists() {
        // Node 1 is a header whose only predecessor is the latch, so the
        // adjacency does not say control enters there; node 0 is where it does,
        // and node 0 is what was recorded.
        let g = chain();
        assert_eq!(g.seeds(), &[0]);
        assert_eq!(g.entry_seeded(), vec![true, false, false]);
    }

    #[test]
    fn test_reaching_follows_the_back_edge_and_counts_the_node_itself() {
        let g = chain();
        assert_eq!(g.reaching(0), HashSet::from([0]), "nothing precedes it");
        assert_eq!(g.reaching(1), HashSet::from([0, 1, 2]), "the latch too");
        assert_eq!(g.reaching(2), HashSet::from([0, 1, 2]));
    }

    #[test]
    fn test_reaching_leaves_out_the_other_arm_of_a_branch() {
        let g = BuiltCfg::new(
            vec![vec![], vec![0], vec![0]],
            vec!["test", "then", "else"],
            vec![1, 2],
            Vec::new(),
            vec![0],
        );
        assert_eq!(g.reaching(2), HashSet::from([0, 2]));
    }

    #[test]
    fn test_entry_of_an_empty_graph_is_none() {
        let g: BuiltCfg<()> =
            BuiltCfg::new(Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        assert_eq!(g.entry(), None, "there is no block to enter");
        assert_eq!(g.node_count(), 0);
        assert!(g.succ().is_empty());
        assert!(g.widen_at().is_empty());
    }

    #[test]
    fn test_dominators_reads_the_graph_the_builder_produced() {
        let g = chain();
        let entry = g.entry().expect("a three-node graph has an entry");
        let dom = g.dominators(entry);
        assert!(dom.dominates(BlockId(1), BlockId(2)));
        assert!(!dom.dominates(BlockId(2), BlockId(1)));
    }

    #[test]
    fn test_nodes_mut_annotates_in_place_without_changing_the_shape() {
        let mut g = chain();
        g.nodes_mut()[2] = "annotated";
        assert_eq!(g.nodes(), &["entry", "header", "annotated"]);
        assert_eq!(g.node_count(), 3, "the payload slice cannot grow");
    }
}
