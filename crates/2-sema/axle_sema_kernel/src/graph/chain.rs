//! Bounded walk of a single-successor chain — follow the parent until it ends.
//!
//! Three lines to write, which is why every hierarchy query rewrote it, and why
//! those copies drifted. A chain ends three ways and a walk modelling only the
//! first is the one that hangs: a root, a cycle, or the caller's depth budget.
//!
//! The cycle is reported rather than absorbed — [`ChainEnd::Cycle`] carries the
//! node it closes onto, which is the one a diagnostic names.
//!
//! The budget is not redundant with the visited set: that ends cycles, this
//! bounds the work on a legitimately deep chain and enforces a language-level
//! limit. Pass `u32::MAX` for cycle safety alone.
//!
//! Language-agnostic (L0, R-09): a node is anything the caller can copy, hash
//! and compare, and `step` is the caller's — so one driver walks a chain whose
//! edges live in a built table and one whose edges are still declarations.

use std::collections::HashSet;
use std::hash::Hash;

/// Why a chain walk stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainEnd<N> {
    /// The last node had no successor — the chain is complete.
    Root,
    /// The walk reached a node it had already visited. Carries the node the
    /// cycle closes back onto, which is the one a diagnostic names.
    Cycle(N),
    /// The walk hit `max_depth` with the chain still going. The nodes yielded
    /// are a prefix, not the whole chain — a caller that treats them as
    /// complete claims more than it saw.
    DepthLimit,
}

/// The result of a chain walk.
///
/// The node list is **private**, and the two accessors are the whole point:
/// [`Chain::seen`] hands back what the walk reached, [`Chain::complete`] hands
/// it back only when the walk saw the chain end. A caller concluding from the
/// *absence* of a node — "no ancestor declares this", "this hierarchy is
/// acyclic" — can only reach the list through [`complete`](Chain::complete), so
/// the check it must not skip is the one the type asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chain<N> {
    nodes: Vec<N>,
    /// Why the walk stopped.
    pub end: ChainEnd<N>,
}

impl<N: Copy + Eq + Hash> Chain<N> {
    /// Every node the walk reached, starting node first, each once.
    ///
    /// For a caller that consumes what is there and draws no conclusion from
    /// what is not — collecting the levels it can see, or looking a node up.
    pub fn seen(&self) -> &[N] {
        &self.nodes
    }

    /// The whole chain, or `None` when the walk was cut short by a cycle or by
    /// the budget.
    ///
    /// For a caller whose answer turns on a node being **absent**. An
    /// incomplete walk proves nothing about what it never reached, so it hands
    /// back nothing rather than a prefix that reads like the whole.
    pub fn complete(&self) -> Option<&[N]> {
        self.is_complete().then_some(&self.nodes[..])
    }

    /// The nodes after the starting one — the ancestors, for a hierarchy.
    ///
    /// `nodes` always holds `start`, so `get(1..)` is `Some`; the default is
    /// the same empty slice a one-node chain yields.
    pub fn beyond_start(&self) -> &[N] {
        self.nodes.get(1..).unwrap_or(&[])
    }

    /// The node a cycle closes back onto, if the walk found one.
    pub fn cycle_node(&self) -> Option<N> {
        match self.end {
            ChainEnd::Cycle(n) => Some(n),
            ChainEnd::Root | ChainEnd::DepthLimit => None,
        }
    }

    /// Whether the walk saw the chain in full. A caller concluding from the
    /// **absence** of something in `nodes` must check this: an incomplete walk
    /// proves nothing about what it never reached.
    pub fn is_complete(&self) -> bool {
        matches!(self.end, ChainEnd::Root)
    }
}

/// Walk from `start` following `step`, at most `max_depth` steps.
///
/// `start` is always yielded, even at `max_depth` 0: the caller asked about it.
///
/// # Examples
/// ```
/// use axle_sema_kernel::graph::chain::{walk_chain, ChainEnd};
///
/// // 3 → 2 → 1 → 0, then no parent.
/// let c = walk_chain(3u32, 16, |n| n.checked_sub(1));
/// assert_eq!(c.seen(), &[3, 2, 1, 0]);
/// assert_eq!(c.end, ChainEnd::Root);
///
/// // A two-node cycle is reported, not absorbed.
/// let c = walk_chain(0u32, 16, |n| Some(1 - n));
/// assert_eq!(c.end, ChainEnd::Cycle(0));
/// ```
pub fn walk_chain<N, F>(start: N, max_depth: u32, mut step: F) -> Chain<N>
where
    N: Copy + Eq + Hash,
    F: FnMut(N) -> Option<N>,
{
    let mut nodes = vec![start];
    let mut seen = HashSet::new();
    seen.insert(start);
    let mut cur = start;

    for _ in 0..max_depth {
        let Some(next) = step(cur) else {
            return Chain {
                nodes,
                end: ChainEnd::Root,
            };
        };
        // Before pushing: a repeat in `nodes` makes a caller counting levels
        // count one too many.
        if !seen.insert(next) {
            return Chain {
                nodes,
                end: ChainEnd::Cycle(next),
            };
        }
        nodes.push(next);
        cur = next;
    }

    // `step` was never consulted for `cur`, so whether the chain continues is
    // unknown. `Root` here would claim an ending the walk did not see.
    Chain {
        nodes,
        end: ChainEnd::DepthLimit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_walk_chain_of_a_lone_node_ends_at_the_root() {
        let c = walk_chain(7u32, 8, |_| None);
        assert_eq!(c.nodes, vec![7]);
        assert_eq!(c.end, ChainEnd::Root);
        assert!(c.is_complete());
        assert!(c.beyond_start().is_empty());
    }

    #[test]
    fn test_walk_chain_yields_every_node_once_in_order() {
        let c = walk_chain(4u32, 16, |n| n.checked_sub(1));
        assert_eq!(c.nodes, vec![4, 3, 2, 1, 0]);
        assert_eq!(c.beyond_start(), &[3, 2, 1, 0]);
    }

    /// The case that hangs a hand-rolled walk. The cycle is reported with the
    /// node it closes onto, so a diagnostic can name it.
    #[test]
    fn test_walk_chain_over_a_two_node_cycle_reports_the_closing_node() {
        let c = walk_chain(0u32, 64, |n| Some(1 - n));
        assert_eq!(c.nodes, vec![0, 1]);
        assert_eq!(c.end, ChainEnd::Cycle(0));
        assert_eq!(c.cycle_node(), Some(0));
        assert!(!c.is_complete());
    }

    #[test]
    fn test_walk_chain_over_a_self_edge_reports_the_node_itself() {
        let c = walk_chain(5u32, 64, Some);
        assert_eq!(c.nodes, vec![5]);
        assert_eq!(c.end, ChainEnd::Cycle(5));
    }

    /// A cycle further down the chain: the prefix before it is still reported.
    #[test]
    fn test_walk_chain_reports_a_cycle_reached_after_a_prefix() {
        // 9 → 8 → 3 → 4 → 3 …
        let c = walk_chain(9u32, 64, |n| match n {
            9 => Some(8),
            8 => Some(3),
            3 => Some(4),
            4 => Some(3),
            _ => None,
        });
        assert_eq!(c.nodes, vec![9, 8, 3, 4]);
        assert_eq!(c.end, ChainEnd::Cycle(3));
    }

    /// The budget bounds work on a deep-but-acyclic chain, and says so rather
    /// than passing the prefix off as the whole chain.
    #[test]
    fn test_walk_chain_past_the_budget_reports_the_depth_limit() {
        let c = walk_chain(100u32, 3, |n| n.checked_sub(1));
        assert_eq!(c.nodes, vec![100, 99, 98, 97]);
        assert_eq!(c.end, ChainEnd::DepthLimit);
        assert!(!c.is_complete());
    }

    /// A zero budget still yields the node the caller asked about.
    #[test]
    fn test_walk_chain_with_no_budget_yields_the_start_alone() {
        let c = walk_chain(2u32, 0, |n| n.checked_sub(1));
        assert_eq!(c.nodes, vec![2]);
        assert_eq!(c.end, ChainEnd::DepthLimit);
    }

    /// The exact frontier of the budget, and the reason `DepthLimit` is not
    /// `Root`. Spending the budget on 2 → 1 → 0 yields all three nodes, but
    /// `step` was never consulted for the last one — so whether the chain
    /// continues is *unknown*, and saying `Root` would claim it ended. One
    /// more unit of budget consults it and settles the question.
    #[test]
    fn test_walk_chain_that_spends_its_whole_budget_does_not_claim_a_root() {
        let exact = walk_chain(2u32, 2, |n| n.checked_sub(1));
        assert_eq!(exact.nodes, vec![2, 1, 0]);
        assert_eq!(exact.end, ChainEnd::DepthLimit);
        assert!(!exact.is_complete(), "the last node was never asked");

        let one_more = walk_chain(2u32, 3, |n| n.checked_sub(1));
        assert_eq!(one_more.nodes, vec![2, 1, 0]);
        assert_eq!(one_more.end, ChainEnd::Root);
    }

    /// `step` is consulted at most once per node, which is what makes the walk
    /// linear even when the caller's step is expensive.
    #[test]
    fn test_walk_chain_consults_each_node_at_most_once() {
        let mut calls = 0;
        let c = walk_chain(6u32, 64, |n| {
            calls += 1;
            n.checked_sub(1)
        });
        assert_eq!(c.nodes.len(), 7);
        assert_eq!(calls, 7, "one step per node, including the terminal None");
    }

    /// The driver is generic over the node type: a caller keying on something
    /// other than an integer walks the same way.
    #[test]
    fn test_walk_chain_over_a_non_integer_node_type() {
        let c = walk_chain("a", 8, |n| match n {
            "a" => Some("b"),
            "b" => Some("c"),
            _ => None,
        });
        assert_eq!(c.nodes, vec!["a", "b", "c"]);
        assert_eq!(c.end, ChainEnd::Root);
    }

    #[test]
    fn test_complete_hands_back_the_whole_chain_only_for_a_root() {
        let c = walk_chain(3u32, 16, |n| n.checked_sub(1));
        assert_eq!(c.complete(), Some(&[3u32, 2, 1, 0][..]));
    }

    /// A caller concluding from absence must not be handed a prefix, but the
    /// prefix stays readable through `seen` for a caller that only collects.
    #[test]
    fn test_complete_withholds_the_prefix_of_a_cycle_and_of_a_budget_cut() {
        let cycle = walk_chain(0u32, 64, |n| Some(1 - n));
        let cut = walk_chain(100u32, 3, |n| n.checked_sub(1));
        assert_eq!(cycle.complete(), None);
        assert_eq!(cut.complete(), None);
        assert_eq!(
            cycle.seen(),
            &[0, 1],
            "the prefix stays visible through seen"
        );
    }

    #[test]
    fn test_cycle_node_names_the_closing_node_only_when_a_cycle_was_found() {
        let root = walk_chain(2u32, 8, |n| n.checked_sub(1));
        let cut = walk_chain(100u32, 1, |n| n.checked_sub(1));
        let cycle = walk_chain(0u32, 8, |n| Some(1 - n));
        assert_eq!(root.cycle_node(), None);
        assert_eq!(cut.cycle_node(), None, "a budget cut is not a cycle");
        assert_eq!(cycle.cycle_node(), Some(0));
    }

    /// Starting mid-cycle: the closing node is the start itself, and the walk
    /// reports the nodes it visited in order, the start first.
    #[test]
    fn test_walk_chain_started_inside_a_cycle_reports_the_start_as_the_closing_node() {
        let c = walk_chain(1u32, 64, |n| match n {
            1 => Some(2),
            2 => Some(0),
            0 => Some(1),
            _ => None,
        });
        assert_eq!(c.seen(), &[1, 2, 0]);
        assert_eq!(c.end, ChainEnd::Cycle(1));
    }

    /// Each step spends one unit of budget, and the cycle shows itself only in
    /// the answer to the second step; a budget of one ends before that answer.
    #[test]
    fn test_walk_chain_budget_of_exactly_the_cycle_length_still_sees_the_cycle() {
        let exact = walk_chain(0u32, 2, |n| Some(1 - n));
        let short = walk_chain(0u32, 1, |n| Some(1 - n));
        assert_eq!(exact.end, ChainEnd::Cycle(0));
        assert_eq!(short.end, ChainEnd::DepthLimit);
    }

    #[test]
    fn test_beyond_start_yields_the_prefix_of_an_ancestors_list_cut_by_the_budget() {
        let c = walk_chain(3u32, 2, |n| n.checked_sub(1));
        assert_eq!(c.beyond_start(), &[2, 1]);
        assert_eq!(c.end, ChainEnd::DepthLimit);
    }

    /// With no budget `step` is never asked, so a start that is in fact a root
    /// is still reported as undecided rather than as a complete chain.
    #[test]
    fn test_walk_chain_with_no_budget_does_not_claim_a_root_it_never_asked_about() {
        let c = walk_chain(7u32, 0, |_| None);
        assert_eq!(c.end, ChainEnd::DepthLimit);
        assert_eq!(c.complete(), None);
    }

    #[test]
    fn test_walk_chain_on_a_cycle_consults_step_exactly_twice() {
        let mut calls = 0u32;
        let c = walk_chain(0u32, 64, |n| {
            calls += 1;
            Some(1 - n)
        });
        assert_eq!(c.end, ChainEnd::Cycle(0));
        assert_eq!(
            calls, 2,
            "the second answer closes the cycle, and nothing asks again"
        );
    }

    /// A budget that never binds must not turn a finished chain into a cut one.
    #[test]
    fn test_walk_chain_with_a_maximal_budget_still_reports_a_root() {
        let c = walk_chain(2u32, u32::MAX, |n| n.checked_sub(1));
        assert_eq!(c.seen(), &[2, 1, 0]);
        assert_eq!(c.end, ChainEnd::Root);
    }
}
