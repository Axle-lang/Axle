//! The constraint graph a bounded relaxation walks, laid out for the walk.
//!
//! A [`Dbc`] is keyed for the lattice — ordered pairs, looked up one at a time —
//! which is the wrong shape for a shortest-path search: every hop would scan
//! every edge and look both endpoints up in an ordered map. [`Graph`] reads the
//! store once into compressed out-edge lists over dense node indices, so a
//! relaxation touches only the edges leaving a node it has just improved.
//!
//! The answers are exactly [`super::relax_from`]'s contract: after `k` rounds a
//! distance is the tightest bound composable from a walk of **≤ k edges**, each
//! round reading the previous round's distances. Only the work changes. A node
//! whose distance did not move in round `k − 1` offers in round `k` the very
//! candidates it offered in round `k − 1`, each of which was then either applied
//! or already beaten, so none can improve anything now — skipping it is exact,
//! and "no improvement this round" still means the row is the full closure.
//!
//! Several rows over one store share one [`Graph`]; a caller that tightens the
//! store between rows mirrors each tightening with [`Graph::tighten`].

use crate::interval::{NEG_INF, POS_INF};
use crate::relational::{BudgetUse, Dbc, DiffKey};

/// Below this key, [`Graph::of`] maps keys to node indices through a table
/// indexed by key; at or above it, through a sorted search. Only the cost of the
/// layout depends on it — never the graph built.
const DENSE_KEY_LIMIT: usize = 4096;

/// The out-edge lists of a [`Dbc`], over dense node indices.
///
/// Built once per store; read by any number of [`Graph::relax`] calls. Nodes are
/// the store's endpoints in ascending key order, so the index ↔ key mapping is a
/// binary search and a row is produced in key order.
#[derive(Debug)]
pub struct Graph {
    /// Index → key, ascending.
    nodes: Vec<u32>,
    /// `offsets[u]..offsets[u + 1]` spans `u`'s out-edges in `targets` / `weights`.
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

impl Graph {
    /// Lay out `dbc`'s edges as out-edge lists.
    pub fn of(dbc: &Dbc) -> Self {
        let max_key = dbc.iter().map(|(k, _)| k.lo.max(k.hi)).max().unwrap_or(0) as usize;
        // Keys are interned densely from zero, so a table indexed by key is the
        // common case; a sparse key space falls back to sorting the endpoints.
        let (nodes, table) = if max_key < DENSE_KEY_LIMIT {
            let mut present = vec![false; max_key + 1];
            for (k, _) in dbc.iter() {
                present[k.lo as usize] = true;
                present[k.hi as usize] = true;
            }
            let mut nodes = Vec::new();
            let table: Vec<usize> = present
                .iter()
                .enumerate()
                .map(|(key, &named)| {
                    if !named {
                        return usize::MAX;
                    }
                    nodes.push(key as u32);
                    nodes.len() - 1
                })
                .collect();
            (nodes, Some(table))
        } else {
            let mut nodes: Vec<u32> = dbc.iter().flat_map(|(k, _)| [k.lo, k.hi]).collect();
            nodes.sort_unstable();
            nodes.dedup();
            (nodes, None)
        };
        let index = |key: u32| match &table {
            Some(t) => t[key as usize],
            None => nodes
                .binary_search(&key)
                .expect("every key of the store was collected into `nodes` above"),
        };
        let mut offsets = vec![0usize; nodes.len() + 1];
        for (k, _) in dbc.iter() {
            offsets[index(k.lo) + 1] += 1;
        }
        for u in 0..nodes.len() {
            offsets[u + 1] += offsets[u];
        }
        let edge_count = offsets[nodes.len()];
        let mut targets = vec![0usize; edge_count];
        let mut weights = vec![0i128; edge_count];
        let mut fill = offsets.clone();
        for (k, bound) in dbc.iter() {
            let u = index(k.lo);
            targets[fill[u]] = index(k.hi);
            weights[fill[u]] = bound.0;
            fill[u] += 1;
        }
        Graph {
            nodes,
            offsets,
            targets,
            weights,
            added: Vec::new(),
        }
    }

    /// Mirror a `tighten` of the store's edge `dk` (`hi − lo ≤ c`), so the graph keeps
    /// answering for the store as it now stands without being laid out again.
    ///
    /// An endpoint the graph has no node for cannot be mirrored; `false` tells
    /// the caller to lay the graph out afresh. A caller pinning rows it read off
    /// this graph never hits that case — both endpoints of a pinned bound were
    /// reached — but the answer must not depend on it.
    pub fn tighten(&mut self, dk: DiffKey, c: i128) -> bool {
        let (Ok(u), Ok(t)) = (
            self.nodes.binary_search(&dk.lo),
            self.nodes.binary_search(&dk.hi),
        ) else {
            return false;
        };
        let laid = self.offsets[u]..self.offsets[u + 1];
        if let Some(e) = laid.into_iter().find(|&e| self.targets[e] == t) {
            self.weights[e] = self.weights[e].min(c);
        } else if let Some(a) = self
            .added
            .iter_mut()
            .find(|a| a.source == u && a.target == t)
        {
            a.bound = a.bound.min(c);
        } else {
            self.added.push(AddedEdge {
                source: u,
                target: t,
                bound: c,
            });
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
        let Ok(source) = self.nodes.binary_search(&lo) else {
            let budget = if max_hops == 0 {
                BudgetUse::Exhausted
            } else {
                BudgetUse::Converged
            };
            return (
                Row {
                    reached: vec![(lo, 0)],
                },
                budget,
            );
        };
        let n = self.nodes.len();
        let mut dist = vec![POS_INF; n];
        dist[source] = 0;
        let mut frontier = vec![source];
        let mut next: Vec<usize> = Vec::new();
        // The round in which a node last entered `next`, so a node improved by
        // several edges in one round joins the frontier once.
        let mut queued_in = vec![0u32; n];
        let mut pending: Vec<(usize, i128)> = Vec::new();
        let mut budget = BudgetUse::Exhausted;
        for round in 1..=max_hops {
            pending.clear();
            for &u in &frontier {
                let du = dist[u];
                let laid = (self.offsets[u]..self.offsets[u + 1])
                    .map(|e| (self.targets[e], self.weights[e]));
                let added = self
                    .added
                    .iter()
                    .filter(|a| a.source == u)
                    .map(|a| (a.target, a.bound));
                for (t, w) in laid.chain(added) {
                    let cand = du.saturating_add(w);
                    if cand < dist[t] {
                        pending.push((t, cand));
                    }
                }
            }
            if pending.is_empty() {
                budget = BudgetUse::Converged;
                break;
            }
            next.clear();
            for &(t, d) in &pending {
                if d < dist[t] {
                    dist[t] = d;
                    if queued_in[t] != round {
                        queued_in[t] = round;
                        next.push(t);
                    }
                }
            }
            std::mem::swap(&mut frontier, &mut next);
        }
        let reached = self
            .nodes
            .iter()
            .zip(&dist)
            .filter(|&(_, &d)| d < POS_INF)
            .map(|(&k, &d)| (k, d))
            .collect();
        (Row { reached }, budget)
    }
}

/// One row of the difference matrix: the tightest bound on `v − lo` for every
/// `v` a relaxation from `lo` reached, in ascending key order. An absent `v` is
/// [`POS_INF`] — nothing proven.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    reached: Vec<(u32, i128)>,
}

impl Row {
    /// The bound on `hi − lo`, or `None` when `hi` was not reached.
    pub fn get(&self, hi: u32) -> Option<i128> {
        self.reached
            .binary_search_by_key(&hi, |&(k, _)| k)
            .ok()
            .map(|i| self.reached[i].1)
    }

    /// `true` when some reached distance is ⊥ — a `MaxBound(NEG_INF)` edge was
    /// composed into the walk, so the constraints behind this row are
    /// unsatisfiable.
    pub fn reaches_bottom(&self) -> bool {
        self.reached.iter().any(|&(_, d)| d == NEG_INF)
    }

    /// The reached `(key, bound)` pairs, in ascending key order.
    pub fn iter(&self) -> impl Iterator<Item = (u32, i128)> + '_ {
        self.reached.iter().copied()
    }
}
