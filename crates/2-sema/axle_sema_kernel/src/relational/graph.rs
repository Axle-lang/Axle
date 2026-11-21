//! The constraint graph a bounded relaxation walks, laid out for the walk.
//!
//! A [`Dbc`](crate::relational::Dbc) is keyed for the lattice — ordered pairs,
//! looked up one at a time — which is the wrong shape for a shortest-path
//! search: every hop would scan every edge and look both endpoints up in an
//! ordered map. [`Graph`] reads the store once into compressed out-edge lists
//! over dense node indices, so a relaxation touches only the edges leaving a
//! node it has just improved.
//!
//! | Module | Holds |
//! |---|---|
//! | `layout` | [`Graph::of`]: numbering the endpoints, bucketing the edges |
//! | `walk` | the bounded relaxation and the buffers it reuses |
//! | `row` | [`Row`], one relaxation's answers by key |
//!
//! Several rows over one store share one [`Graph`]; a caller that tightens the
//! store between rows mirrors each tightening with [`Graph::tighten`].

mod layout;
mod row;
mod walk;

#[cfg(test)]
mod tests;

pub use row::Row;

use crate::interval::POS_INF;
use crate::relational::{BudgetUse, DiffKey};

use walk::Walk;

/// The out-edge lists of a store, over dense node indices.
///
/// Built once per store; read by any number of [`Graph::relax`] calls.
///
/// Nodes are the store's endpoints in ascending key order, so the index ↔ key
/// mapping is a binary search and a row is produced in key order.
#[derive(Debug)]
pub struct Graph {
    /// Node index → key, ascending.
    nodes: Vec<u32>,
    /// `offsets[node]..offsets[node + 1]` spans the out-edges of `node` in
    /// `targets` / `weights`.
    offsets: Vec<usize>,
    /// Target node index of each out-edge.
    targets: Vec<usize>,
    /// Bound `c` of each out-edge `lo →(c) hi`.
    weights: Vec<i128>,
    /// Edges added by [`Graph::tighten`] that the store did not hold when the
    /// graph was laid out.
    added: Vec<AddedEdge>,
}

/// An out-edge [`Graph::tighten`] added after the layout, by node index.
#[derive(Debug, Clone, Copy)]
struct AddedEdge {
    source: usize,
    target: usize,
    bound: i128,
}

/// One out-edge as a walk reads it: where it leads, and the bound it carries.
#[derive(Clone, Copy)]
struct OutEdge {
    target: usize,
    bound: i128,
}

impl Graph {
    /// Mirror a `tighten` of the store's edge `dk` (`hi − lo ≤ c`), so the graph
    /// keeps answering for the store as it now stands without being laid out
    /// again.
    ///
    /// An endpoint the graph has no node for cannot be mirrored; `false` tells
    /// the caller to lay the graph out afresh. A caller pinning rows it read off
    /// this graph never hits that case — both endpoints of a pinned bound were
    /// reached — but the answer must not depend on it.
    #[must_use]
    pub fn tighten(&mut self, dk: DiffKey, c: i128) -> bool {
        let (Some(source), Some(target)) = (self.node_of(dk.lo), self.node_of(dk.hi)) else {
            return false;
        };
        if let Some(slot) = self.laid_slot(source, target) {
            self.weights[slot] = self.weights[slot].min(c);
            return true;
        }
        let already_added = self
            .added
            .iter_mut()
            .find(|edge| edge.source == source && edge.target == target);
        match already_added {
            Some(edge) => edge.bound = edge.bound.min(c),
            None => self.added.push(AddedEdge {
                source,
                target,
                bound: c,
            }),
        }
        true
    }

    /// One bounded Bellman–Ford from `lo`: the tightest bound on `v − lo` for
    /// every `v` reachable in `≤ max_hops` edges, and what stopped the walk.
    ///
    /// A source the store never names reaches only itself; it converges at the
    /// first round, which finds nothing to relax, exactly as a scan of every
    /// edge would.
    pub fn relax(&self, lo: u32, max_hops: u32) -> (Row, BudgetUse) {
        let Some(source) = self.node_of(lo) else {
            let budget = match max_hops {
                0 => BudgetUse::Exhausted,
                _ => BudgetUse::Converged,
            };
            return (Row::of_source_alone(lo), budget);
        };
        let mut walk = Walk::default();
        let budget = walk.run(self, source, max_hops);
        (Row::of_reached(&self.nodes, walk.distances()), budget)
    }

    /// Every finite bound on `hi − lo` between two of `keys`, one relaxation per
    /// `lo`, in the order of `keys`.
    ///
    /// The same answers as one [`Graph::relax`] per key read through its
    /// [`Row`], without the rows: the walks share their buffers, and a key that
    /// has no out-edge is not walked, because it reaches only itself.
    pub fn bounds_among(&self, keys: &[u32], max_hops: u32) -> Vec<(DiffKey, i128)> {
        let named: Vec<(u32, usize)> = keys
            .iter()
            .filter_map(|&key| Some((key, self.node_of(key)?)))
            .collect();
        let mut found = Vec::new();
        let mut walk = Walk::default();
        for &(lo, source) in &named {
            if !self.has_out_edge(source) {
                continue;
            }
            walk.run(self, source, max_hops);
            for &(hi, target) in &named {
                let bound = walk.distances()[target];
                if hi != lo && bound < POS_INF {
                    found.push((DiffKey::new(hi, lo), bound));
                }
            }
        }
        found
    }

    /// Whether an edge leaves `lo`. Without one, a relaxation from `lo` reaches
    /// only `lo` itself, so a caller reading other keys off its row can skip it.
    pub fn leads_out_of(&self, lo: u32) -> bool {
        self.node_of(lo)
            .is_some_and(|source| self.has_out_edge(source))
    }

    fn node_of(&self, key: u32) -> Option<usize> {
        self.nodes.binary_search(&key).ok()
    }

    /// Where the layout stored the edge `source → target`, if it held one.
    fn laid_slot(&self, source: usize, target: usize) -> Option<usize> {
        (self.offsets[source]..self.offsets[source + 1]).find(|&slot| self.targets[slot] == target)
    }

    fn has_out_edge(&self, node: usize) -> bool {
        self.out_edges(node).next().is_some()
    }

    /// The edges leaving `node`: the ones the layout stored, then the ones
    /// [`Graph::tighten`] added since.
    fn out_edges(&self, node: usize) -> impl Iterator<Item = OutEdge> + '_ {
        let laid = (self.offsets[node]..self.offsets[node + 1]).map(|slot| OutEdge {
            target: self.targets[slot],
            bound: self.weights[slot],
        });
        let added = self
            .added
            .iter()
            .filter(move |edge| edge.source == node)
            .map(|edge| OutEdge {
                target: edge.target,
                bound: edge.bound,
            });
        laid.chain(added)
    }
}
