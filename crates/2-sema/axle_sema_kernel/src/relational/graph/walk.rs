//! The bounded relaxation over a [`Graph`], and the buffers it reuses.
//!
//! After `k` rounds a distance is the tightest bound composable from a walk of
//! **≤ k edges**: each round reads the distances of the previous one, and
//! applies what it found only once it has read them all.
//!
//! Only the nodes whose distance moved in round `k − 1` are read in round `k`.
//! A node that did not move offers the candidates it offered the round before,
//! each of which was then applied or already beaten, so skipping it is exact,
//! and a round that improves nothing means the distances are the full closure.

use std::mem;

use crate::interval::{sat_add, POS_INF};
use crate::relational::BudgetUse;

use super::Graph;

/// One relaxation's buffers, kept between walks so a closure over many keys
/// allocates them once.
#[derive(Default)]
pub(super) struct Walk {
    /// Tightest bound found so far, by node index; [`POS_INF`] when unreached.
    distances: Vec<i128>,
    /// Nodes whose distance moved in the previous round.
    frontier: Vec<usize>,
    /// The frontier being built for the next round.
    next_frontier: Vec<usize>,
    /// The round in which each node last joined `next_frontier`.
    joined_in_round: Vec<u32>,
    /// What this round found, as `(node, tighter distance)`.
    improvements: Vec<(usize, i128)>,
}

impl Walk {
    /// Relax from `source` for at most `max_hops` rounds, and say what stopped
    /// the walk. The distances are left in [`Walk::distances`].
    pub(super) fn run(&mut self, graph: &Graph, source: usize, max_hops: u32) -> BudgetUse {
        self.start(graph.nodes.len(), source);
        for round in 1..=max_hops {
            self.find_improvements(graph);
            if self.improvements.is_empty() {
                return BudgetUse::Converged;
            }
            self.apply_improvements(round);
        }
        match max_hops {
            // No composition was attempted, so nothing was learnt about the closure.
            0 => BudgetUse::Exhausted,
            // The last round may have been the one that settled the closure.
            _ => self.closure_is_reached(graph),
        }
    }

    /// Whether one more round would change nothing; leaves the distances alone.
    fn closure_is_reached(&mut self, graph: &Graph) -> BudgetUse {
        self.find_improvements(graph);
        match self.improvements.is_empty() {
            true => BudgetUse::Converged,
            false => BudgetUse::Exhausted,
        }
    }

    /// The distance of every node from the source of the last walk.
    pub(super) fn distances(&self) -> &[i128] {
        &self.distances
    }

    fn start(&mut self, node_count: usize, source: usize) {
        self.distances.clear();
        self.distances.resize(node_count, POS_INF);
        self.distances[source] = 0;
        self.joined_in_round.clear();
        self.joined_in_round.resize(node_count, 0);
        self.frontier.clear();
        self.frontier.push(source);
    }

    fn find_improvements(&mut self, graph: &Graph) {
        self.improvements.clear();
        for &node in &self.frontier {
            let distance = self.distances[node];
            for edge in graph.out_edges(node) {
                let candidate = sat_add(distance, edge.bound);
                if candidate < self.distances[edge.target] {
                    self.improvements.push((edge.target, candidate));
                }
            }
        }
    }

    fn apply_improvements(&mut self, round: u32) {
        self.next_frontier.clear();
        for &(node, distance) in &self.improvements {
            if distance >= self.distances[node] {
                continue;
            }
            self.distances[node] = distance;
            if self.joined_in_round[node] != round {
                self.joined_in_round[node] = round;
                self.next_frontier.push(node);
            }
        }
        mem::swap(&mut self.frontier, &mut self.next_frontier);
    }
}
