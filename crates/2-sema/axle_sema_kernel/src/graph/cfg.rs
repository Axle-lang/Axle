//! Control-flow-graph assembly — the language-agnostic plumbing a sema
//! analysis reuses instead of hand-rolling a predecessor graph.
//!
//! [`CfgGraph`] owns the two parallel arrays every structured-CFG builder
//! maintains — the predecessor lists (`preds[node]` = the nodes whose
//! out-state flows into `node`) and a per-node payload the caller attaches
//! (a transfer descriptor, a source span, …) — and keeps them in lock-step:
//! [`push`](CfgGraph::push) appends both, so a node index is always valid in
//! both.
//!
//! Branches wire a node to several predecessors up front; a loop's back edge is
//! added after the body is built with [`add_edge`](CfgGraph::add_edge).
//!
//! **Every id that enters the predecessor lists is validated as it enters.**
//! A predecessor is an index into these very lists, and the engines built on
//! them ([`crate::dataflow::forward_dataflow_widened`],
//! [`crate::graph::dominators::DomTree::from_preds`]) dereference it directly.
//!
//! So both writers — [`push`](CfgGraph::push)'s `entry_preds` and
//! [`add_edge`](CfgGraph::add_edge)'s `from` / `node` — reject an id no
//! [`push`](CfgGraph::push) has minted, and an out-of-range predecessor is a
//! state this type cannot be brought into rather than a panic deep inside a
//! solver.
//!
//! The graph names no domain type: node ids are bare `usize`, and the payload
//! `N` is a caller generic, so it stays L0 (R-09). The
//! [`preds()`](CfgGraph::preds) view feeds
//! [`crate::dataflow::forward_dataflow_widened`] directly.

use std::collections::{HashMap, HashSet};
use std::fmt::{self, Display, Formatter};

use crate::dataflow::{self, Entry};
use crate::graph::dominators::invert;

/// A predecessor-graph accumulator with a per-node payload `N`.
#[derive(Debug)]
pub struct CfgGraph<N> {
    preds: Vec<Vec<usize>>,
    nodes: Vec<N>,
}

/// A graph operation that named a node index outside `[0, node_count)`.
///
/// Returned rather than panicked: the kernel is infallible, so a caller
/// bug (an edge to a not-yet-pushed node) surfaces as a value the caller
/// handles, never a process abort.
#[derive(Debug, PartialEq, Eq)]
pub enum CfgError {
    /// An edge targeted a node that has not been pushed — [`CfgGraph::add_edge`]'s
    /// `node`, or a jump target declared to
    /// [`open_loop`](crate::graph::structured::StructuredCfg::open_loop).
    EdgeNodeOutOfRange {
        /// The out-of-range target node index.
        node: usize,
        /// The number of nodes pushed so far (the valid range is `0..count`).
        node_count: usize,
    },
    /// An in-edge named a source node that has not been pushed — an entry
    /// predecessor of [`CfgGraph::push`], or [`CfgGraph::add_edge`]'s `from`.
    PredOutOfRange {
        /// The out-of-range predecessor index.
        pred: usize,
        /// The number of nodes pushed so far (the valid range is `0..count`).
        node_count: usize,
    },
}

impl Display for CfgError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            CfgError::EdgeNodeOutOfRange { node, node_count } => write!(
                f,
                "cfg edge targets node {node}, out of range for {node_count} pushed node(s)"
            ),
            CfgError::PredOutOfRange { pred, node_count } => write!(
                f,
                "cfg edge comes from node {pred}, out of range for {node_count} pushed node(s)"
            ),
        }
    }
}

impl<N> Default for CfgGraph<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<N> CfgGraph<N> {
    /// An empty graph.
    pub fn new() -> Self {
        Self {
            preds: Vec::new(),
            nodes: Vec::new(),
        }
    }

    /// The number of nodes so far (the index the next [`push`](Self::push)
    /// returns).
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Append a node carrying `payload`, with in-edges from `entry_preds`;
    /// returns its index. The payload and predecessor list stay index-paired.
    ///
    /// # Errors
    /// [`CfgError::PredOutOfRange`] when an entry predecessor has not been
    /// pushed — including the id this call is about to mint, since a node is
    /// not its own predecessor until an edge says so. A self-loop, like every
    /// other edge to a node built later, is [`add_edge`](Self::add_edge)'s job.
    /// Nothing is appended on refusal, so a caller that bails leaves the graph
    /// as it found it.
    pub fn push(&mut self, payload: N, entry_preds: &[usize]) -> Result<usize, CfgError> {
        let node_count = self.nodes.len();
        if let Some(&pred) = entry_preds.iter().find(|&&p| p >= node_count) {
            return Err(CfgError::PredOutOfRange { pred, node_count });
        }
        self.preds.push(entry_preds.to_vec());
        self.nodes.push(payload);
        Ok(node_count)
    }

    /// Add an extra in-edge `from → node`, e.g. a `while` body's back edge to
    /// its header, discovered only after the body is built.
    ///
    /// # Errors
    /// [`CfgError::EdgeNodeOutOfRange`] when `node` has not been pushed,
    /// [`CfgError::PredOutOfRange`] when `from` has not been. Both ends are
    /// checked because both end up in a predecessor list: the target selects
    /// the list, the source is the value stored in it. The edge is added only
    /// if both hold.
    pub fn add_edge(&mut self, from: usize, node: usize) -> Result<(), CfgError> {
        let node_count = self.nodes.len();
        if from >= node_count {
            return Err(CfgError::PredOutOfRange {
                pred: from,
                node_count,
            });
        }
        match self.preds.get_mut(node) {
            Some(preds) => {
                preds.push(from);
                Ok(())
            }
            None => Err(CfgError::EdgeNodeOutOfRange { node, node_count }),
        }
    }

    /// The predecessor lists, ready to feed
    /// [`crate::dataflow::forward_dataflow_widened`].
    pub fn preds(&self) -> &[Vec<usize>] {
        &self.preds
    }

    /// The successor lists, materialised by inverting the predecessor
    /// adjacency: `succ[from]` holds every node `to` with an edge `from → to`.
    /// Successor order within a list follows ascending target index and is not
    /// the source order edges were pushed in.
    ///
    /// A successor view lets a cycle or forward-dataflow consumer read
    /// out-edges without hand-rolling a transpose of [`preds`](Self::preds).
    pub fn succ(&self) -> Vec<Vec<usize>> {
        invert(&self.preds, self.preds.len())
    }

    /// Every node with a path to one of `seeds`, the seeds included: over a
    /// call graph, whoever can end up calling a seed.
    #[must_use]
    pub fn reaching(&self, seeds: impl IntoIterator<Item = u32>) -> HashSet<u32> {
        self.reaching_through(seeds, |_| true)
    }

    /// [`Self::reaching`], where the walk enters only the nodes `admits`
    /// accepts. A refused node is left out and so is whatever reaches a seed
    /// through it alone; a seed is taken as given.
    ///
    /// An id no node carries has no predecessor, so it reaches nothing.
    #[must_use]
    pub fn reaching_through(
        &self,
        seeds: impl IntoIterator<Item = u32>,
        admits: impl Fn(u32) -> bool,
    ) -> HashSet<u32> {
        self.roads_to(seeds, admits).into_keys().collect()
    }

    /// [`Self::reaching_through`], where each node also says its next step
    /// towards a seed: over a call graph, the callee through which a function
    /// ends up calling one.
    #[must_use]
    pub fn roads_to(
        &self,
        seeds: impl IntoIterator<Item = u32>,
        admits: impl Fn(u32) -> bool,
    ) -> HashMap<u32, Entry<u32>> {
        dataflow::propagate_traced(seeds, |node| {
            self.preds
                .get(node as usize)
                .into_iter()
                .flatten()
                .filter_map(|&pred| u32::try_from(pred).ok())
                .filter(|&pred| admits(pred))
                .collect::<Vec<u32>>()
        })
    }

    /// The per-node payloads, index-aligned with [`preds`](Self::preds).
    pub fn nodes(&self) -> &[N] {
        &self.nodes
    }

    /// Mutable access to the per-node payloads, index-aligned with
    /// [`preds`](Self::preds). A structured builder discovers a node's
    /// descriptor while walking the statement it holds — i.e. *after* the node
    /// has to exist — so it pushes a default payload and fills it here. The
    /// slice cannot grow, so the payload / predecessor lock-step is preserved.
    pub fn nodes_mut(&mut self) -> &mut [N] {
        &mut self.nodes
    }

    /// Consume the graph into its `(preds, payloads)` arrays.
    pub fn into_parts(self) -> (Vec<Vec<usize>>, Vec<N>) {
        (self.preds, self.nodes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_graph_has_no_nodes() {
        let g: CfgGraph<()> = CfgGraph::new();
        assert_eq!(g.node_count(), 0);
        assert!(g.preds().is_empty());
    }

    /// `0 → 1 → 2`, `3 → 2`, and `4` on its own.
    fn two_roads_to_one_node() -> CfgGraph<()> {
        let mut g = CfgGraph::new();
        let first = g.push((), &[]).expect("no predecessors");
        let middle = g.push((), &[first]).expect("pushed");
        let target = g.push((), &[middle]).expect("pushed");
        let other = g.push((), &[]).expect("no predecessors");
        g.push((), &[]).expect("no predecessors");
        g.add_edge(other, target).expect("both ends pushed");
        g
    }

    #[test]
    fn test_reaching_takes_every_road_to_a_seed_and_the_seed() {
        let g = two_roads_to_one_node();
        assert_eq!(g.reaching([2]), HashSet::from([0, 1, 2, 3]));
        assert_eq!(g.reaching([4]), HashSet::from([4]));
        assert!(g.reaching([]).is_empty());
    }

    #[test]
    fn test_reaching_through_a_refused_node_stops_the_road_behind_it() {
        let g = two_roads_to_one_node();
        assert_eq!(
            g.reaching_through([2], |node| node != 1),
            HashSet::from([2, 3])
        );
    }

    /// Each node steps to the neighbour that leads to a seed, a node on a cycle
    /// included, and a refused one gives nobody a road.
    #[test]
    fn test_roads_to_names_the_next_step_towards_a_seed() {
        let g = two_roads_to_one_node();
        let roads = g.roads_to([2], |_| true);
        assert_eq!(roads.get(&2), Some(&Entry::Seed));
        for (node, entry) in &roads {
            let mut at = (*node, *entry);
            let mut steps = 0;
            while let Entry::From(next) = at.1 {
                assert!(
                    g.preds()[next as usize].contains(&(at.0 as usize)),
                    "{} has an edge to {next}",
                    at.0
                );
                at = (next, roads[&next]);
                steps += 1;
                assert!(steps <= roads.len(), "the road from {node} never ends");
            }
        }
        assert!(!g.roads_to([2], |node| node != 1).contains_key(&1));
    }

    #[test]
    fn test_roads_to_two_seeds_steps_to_the_nearest() {
        // 0 → 1 → 2, and 0 → 3: from 0, seed 3 is one step away and 2 is two.
        let mut g = CfgGraph::new();
        let caller = g.push((), &[]).expect("no predecessors");
        let middle = g.push((), &[caller]).expect("pushed");
        g.push((), &[middle]).expect("pushed");
        g.push((), &[caller]).expect("pushed");
        let roads = g.roads_to([2, 3], |_| true);
        assert_eq!(roads[&0], Entry::From(3));
        assert_eq!(roads[&1], Entry::From(2));
    }

    #[test]
    fn test_reaching_an_unknown_seed_reaches_nothing_else() {
        assert_eq!(two_roads_to_one_node().reaching([9]), HashSet::from([9]));
    }

    #[test]
    fn push_returns_sequential_indices_and_pairs_payloads() {
        let mut g = CfgGraph::new();
        let a = g.push('a', &[]).expect("no predecessors");
        let b = g.push('b', &[a]).expect("a is pushed");
        let c = g.push('c', &[b]).expect("b is pushed");
        assert_eq!((a, b, c), (0, 1, 2));
        assert_eq!(g.nodes(), &['a', 'b', 'c']);
        assert_eq!(g.preds(), &[vec![], vec![0], vec![1]]);
    }

    #[test]
    fn test_push_with_an_unpushed_predecessor_is_rejected_and_changes_nothing() {
        // The contract `DomTree::from_preds` and the forward solvers are written
        // against: every id in a predecessor list indexes a real node. It holds
        // because it is enforced where the list is written, not assumed where it
        // is read.
        let mut g = CfgGraph::new();
        let a = g.push("a", &[]).expect("no predecessors");
        assert_eq!(
            g.push("b", &[a, 7]),
            Err(CfgError::PredOutOfRange {
                pred: 7,
                node_count: 1
            })
        );
        assert_eq!(g.node_count(), 1, "the refused node was not appended");
        assert_eq!(g.preds(), &[Vec::<usize>::new()]);
    }

    #[test]
    fn test_push_rejects_the_id_it_is_about_to_mint_as_its_own_predecessor() {
        // A self-loop is an edge to a node that exists; at `push` time it does
        // not yet, so the id is out of range like any other. `add_edge` is where
        // a self-loop is wired.
        let mut g: CfgGraph<&str> = CfgGraph::new();
        assert_eq!(
            g.push("header", &[0]),
            Err(CfgError::PredOutOfRange {
                pred: 0,
                node_count: 0
            })
        );
        let h = g.push("header", &[]).expect("no predecessors");
        assert_eq!(g.add_edge(h, h), Ok(()), "the self-loop is wired after");
        assert_eq!(g.preds()[h], vec![h]);
    }

    #[test]
    fn branch_merge_wires_two_predecessors() {
        // cond → {then, else} → merge
        let mut g = CfgGraph::new();
        let cond = g.push("cond", &[]).expect("no predecessors");
        let then = g.push("then", &[cond]).expect("cond is pushed");
        let els = g.push("else", &[cond]).expect("cond is pushed");
        let merge = g.push("merge", &[then, els]).expect("both arms are pushed");
        assert_eq!(g.preds()[merge], vec![then, els]);
    }

    #[test]
    fn add_edge_appends_a_back_edge() {
        // header → body → (back edge) header
        let mut g = CfgGraph::new();
        let header = g.push("header", &[]).expect("no predecessors");
        let body = g.push("body", &[header]).expect("header is pushed");
        assert_eq!(g.add_edge(body, header), Ok(()));
        assert_eq!(g.preds()[header], vec![body]);
        let (preds, nodes) = g.into_parts();
        assert_eq!(preds.len(), 2);
        assert_eq!(nodes, vec!["header", "body"]);
    }

    #[test]
    fn add_edge_to_an_unpushed_node_returns_err_not_panic() {
        // The operation that could index out of range yields a value instead:
        // the kernel never panics on a caller bug.
        let mut g = CfgGraph::new();
        let a = g.push("a", &[]).expect("no predecessors");
        assert_eq!(
            g.add_edge(a, 7),
            Err(CfgError::EdgeNodeOutOfRange {
                node: 7,
                node_count: 1
            })
        );
        // The graph is unchanged by the rejected edge.
        assert_eq!(g.preds(), &[Vec::<usize>::new()]);
    }

    #[test]
    fn test_add_edge_from_an_unpushed_source_is_rejected_and_changes_nothing() {
        // The source is the value that lands in the predecessor list, so it is
        // checked as strictly as the target.
        let mut g = CfgGraph::new();
        let a = g.push("a", &[]).expect("no predecessors");
        assert_eq!(
            g.add_edge(9, a),
            Err(CfgError::PredOutOfRange {
                pred: 9,
                node_count: 1
            })
        );
        assert_eq!(g.preds(), &[Vec::<usize>::new()]);
    }

    #[test]
    fn succ_inverts_preds_into_out_edges() {
        // cond → {then, else} → merge, plus a merge → cond back edge.
        let mut g = CfgGraph::new();
        let cond = g.push("cond", &[]).expect("no predecessors");
        let then = g.push("then", &[cond]).expect("cond is pushed");
        let els = g.push("else", &[cond]).expect("cond is pushed");
        let merge = g.push("merge", &[then, els]).expect("both arms are pushed");
        assert_eq!(g.add_edge(merge, cond), Ok(()));
        let succ = g.succ();
        // cond fans out to both arms; the arms feed the merge; the merge's
        // back edge points at cond.
        assert_eq!(succ[cond], vec![then, els]);
        assert_eq!(succ[then], vec![merge]);
        assert_eq!(succ[els], vec![merge]);
        assert_eq!(succ[merge], vec![cond]);
    }

    #[test]
    fn succ_of_empty_graph_is_empty() {
        let g: CfgGraph<()> = CfgGraph::new();
        assert!(g.succ().is_empty());
    }

    #[test]
    fn add_edge_allows_a_duplicate_edge() {
        // Dedup is the caller's job; the accumulator records what it is told.
        let mut g = CfgGraph::new();
        let a = g.push("a", &[]).expect("no predecessors");
        let b = g.push("b", &[]).expect("no predecessors");
        assert_eq!(g.add_edge(a, b), Ok(()));
        assert_eq!(g.add_edge(a, b), Ok(()));
        assert_eq!(g.preds()[b], vec![a, a]);
    }

    #[test]
    fn test_add_edge_with_both_ends_unpushed_names_the_source_first() {
        let mut g: CfgGraph<()> = CfgGraph::new();
        assert_eq!(
            g.add_edge(9, 7),
            Err(CfgError::PredOutOfRange {
                pred: 9,
                node_count: 0
            }),
            "the source is checked before the target"
        );
    }

    #[test]
    fn test_a_refused_push_does_not_consume_an_index() {
        let mut g: CfgGraph<char> = CfgGraph::new();
        assert_eq!(g.push('a', &[]), Ok(0));
        assert!(g.push('b', &[5]).is_err());
        assert_eq!(
            g.push('c', &[0]),
            Ok(1),
            "the index after the last accepted node is the one handed out"
        );
    }

    #[test]
    fn test_nodes_mut_rewrites_a_payload_in_place_without_growing_the_graph() {
        let mut g: CfgGraph<&str> = CfgGraph::new();
        g.push("placeholder", &[]).expect("no predecessors");
        g.nodes_mut()[0] = "descriptor";
        assert_eq!(g.nodes(), &["descriptor"]);
        assert_eq!(g.node_count(), 1);
    }

    #[test]
    fn test_succ_keeps_a_repeated_edge_as_a_repeated_successor() {
        let mut g: CfgGraph<()> = CfgGraph::new();
        let a = g.push((), &[]).expect("no predecessors");
        let b = g.push((), &[]).expect("no predecessors");
        g.add_edge(a, b).expect("both pushed");
        g.add_edge(a, b).expect("both pushed");
        assert_eq!(g.succ()[a], vec![b, b], "deduplication is the caller's job");
    }

    #[test]
    fn test_into_parts_keeps_the_predecessor_and_payload_lists_aligned() {
        let mut g = CfgGraph::new();
        let a = g.push('a', &[]).expect("no predecessors");
        let b = g.push('b', &[a]).expect("a is pushed");
        g.push('c', &[b]).expect("b is pushed");
        let (preds, nodes) = g.into_parts();
        assert_eq!(preds.len(), nodes.len());
        assert_eq!(preds[2], vec![1]);
        assert_eq!(nodes[2], 'c');
    }
}
