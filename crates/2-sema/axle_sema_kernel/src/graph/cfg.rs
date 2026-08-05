//! Control-flow-graph assembly — the language-agnostic plumbing a sema
//! analysis reuses instead of hand-rolling a predecessor graph.
//!
//! [`CfgGraph`] owns the two parallel arrays every structured-CFG builder
//! maintains — the predecessor lists (`preds[node]` = the nodes whose
//! out-state flows into `node`) and a per-node payload the caller attaches
//! (a transfer descriptor, a source span, …) — and keeps them in lock-step:
//! [`push`](CfgGraph::push) appends both, so a node index is always valid in
//! both. Branches wire a node to several predecessors up front; a loop's
//! back edge is added after the body is built with
//! [`add_edge`](CfgGraph::add_edge).
//!
//! The graph names no domain type: node ids are bare `usize`, and the
//! payload `N` is a caller generic, so it stays L0 (R-09). The
//! `preds()` view feeds [`crate::dataflow::forward_dataflow`] directly.

/// A predecessor-graph accumulator with a per-node payload `N`.
pub struct CfgGraph<N> {
    preds: Vec<Vec<usize>>,
    nodes: Vec<N>,
}

/// An edge operation that named a node index outside `[0, node_count)`.
///
/// Returned rather than panicked: the kernel is infallible, so a caller
/// bug (an edge to a not-yet-pushed node) surfaces as a value the caller
/// handles, never a process abort.
#[derive(Debug, PartialEq, Eq)]
pub enum CfgError {
    /// [`CfgGraph::add_edge`] targeted a node that has not been pushed.
    EdgeNodeOutOfRange {
        /// The out-of-range target node index.
        node: usize,
        /// The number of nodes pushed so far (the valid range is `0..count`).
        node_count: usize,
    },
}

impl std::fmt::Display for CfgError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CfgError::EdgeNodeOutOfRange { node, node_count } => write!(
                f,
                "cfg edge targets node {node}, out of range for {node_count} pushed node(s)"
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
    pub fn push(&mut self, payload: N, entry_preds: &[usize]) -> usize {
        let id = self.nodes.len();
        self.preds.push(entry_preds.to_vec());
        self.nodes.push(payload);
        id
    }

    /// Add an extra in-edge `from → node`, e.g. a `while` body's back edge to
    /// its header, discovered only after the body is built.
    ///
    /// # Errors
    /// [`CfgError::EdgeNodeOutOfRange`] when `node` has not been pushed. The
    /// caller minted `node` via [`push`](Self::push), so a valid index cannot
    /// fail — the `Result` exists so the impossible case is a value, not a
    /// panic (this crate is infallible-by-construction).
    pub fn add_edge(&mut self, from: usize, node: usize) -> Result<(), CfgError> {
        match self.preds.get_mut(node) {
            Some(preds) => {
                preds.push(from);
                Ok(())
            }
            None => Err(CfgError::EdgeNodeOutOfRange {
                node,
                node_count: self.nodes.len(),
            }),
        }
    }

    /// The predecessor lists, ready to feed
    /// [`crate::dataflow::forward_dataflow`].
    pub fn preds(&self) -> &[Vec<usize>] {
        &self.preds
    }

    /// The successor lists, materialised by inverting the predecessor
    /// adjacency: `succ[from]` holds every node `to` with an edge
    /// `from → to`. Successor order within a list follows ascending target
    /// index and is not the source order edges were pushed in. A successor
    /// view lets a cycle or forward-dataflow consumer read out-edges without
    /// hand-rolling a transpose of [`preds`](Self::preds).
    pub fn succ(&self) -> Vec<Vec<usize>> {
        let n = self.preds.len();
        let mut succ = vec![Vec::new(); n];
        for (to, sources) in self.preds.iter().enumerate() {
            for &from in sources {
                if from < n {
                    succ[from].push(to);
                }
            }
        }
        succ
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

    #[test]
    fn push_returns_sequential_indices_and_pairs_payloads() {
        let mut g = CfgGraph::new();
        let a = g.push('a', &[]);
        let b = g.push('b', &[a]);
        let c = g.push('c', &[b]);
        assert_eq!((a, b, c), (0, 1, 2));
        assert_eq!(g.nodes(), &['a', 'b', 'c']);
        assert_eq!(g.preds(), &[vec![], vec![0], vec![1]]);
    }

    #[test]
    fn branch_merge_wires_two_predecessors() {
        // cond → {then, else} → merge
        let mut g = CfgGraph::new();
        let cond = g.push("cond", &[]);
        let then = g.push("then", &[cond]);
        let els = g.push("else", &[cond]);
        let merge = g.push("merge", &[then, els]);
        assert_eq!(g.preds()[merge], vec![then, els]);
    }

    #[test]
    fn add_edge_appends_a_back_edge() {
        // header → body → (back edge) header
        let mut g = CfgGraph::new();
        let header = g.push("header", &[]);
        let body = g.push("body", &[header]);
        assert_eq!(g.add_edge(body, header), Ok(()));
        assert_eq!(g.preds()[header], vec![body]);
        let (preds, nodes) = g.into_parts();
        assert_eq!(preds.len(), 2);
        assert_eq!(nodes, vec!["header", "body"]);
    }

    #[test]
    fn add_edge_to_an_unpushed_node_returns_err_not_panic() {
        // The one operation that could have indexed out of range now yields a
        // value — the kernel never panics on a caller bug.
        let mut g = CfgGraph::new();
        let a = g.push("a", &[]);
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
    fn succ_inverts_preds_into_out_edges() {
        // cond → {then, else} → merge, plus a merge → cond back edge.
        let mut g = CfgGraph::new();
        let cond = g.push("cond", &[]);
        let then = g.push("then", &[cond]);
        let els = g.push("else", &[cond]);
        let merge = g.push("merge", &[then, els]);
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
        let a = g.push("a", &[]);
        let b = g.push("b", &[]);
        assert_eq!(g.add_edge(a, b), Ok(()));
        assert_eq!(g.add_edge(a, b), Ok(()));
        assert_eq!(g.preds()[b], vec![a, a]);
    }
}
