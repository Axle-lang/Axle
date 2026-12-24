//! Greatest fixpoint of a **conjunctive** system, solved in one propagation.
//!
//! Each node holds only if every node it needs holds, and some nodes are
//! refuted outright. The largest self-consistent set is then the complement of
//! what the refuted nodes reach along the *needed-by* edges: a node falls
//! exactly when something it needs, directly or through a chain, was refuted.
//!
//! A cycle nothing refutes stands, which is the optimistic answer a greatest
//! fixpoint owes mutually backed facts.
//!
//! [`refine_greatest_fixpoint`](super::refine_greatest_fixpoint) solves the
//! same system for an arbitrary monotone verdict by asking again every round.
//!
//! When the verdict is a conjunction of other nodes, the edges are known and
//! the answer costs one visit per node and per edge.
//!
//! Entry: a universe size, then refutations and needs in any order. Exit: one
//! flag per node.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use super::worklist::propagate_bounded;

/// A conjunctive system over the nodes `0..universe`.
#[derive(Debug, Clone)]
pub struct Requirements {
    /// Node → the nodes that need it.
    needed_by: Vec<Vec<u32>>,
    refuted: Vec<u32>,
}

impl Requirements {
    /// A system in which every node of `0..universe` holds unconditionally.
    ///
    /// The universe stops at what the propagation can number: a node past it
    /// is outside, and [`Self::holding`] has no flag for it.
    pub fn over(universe: usize) -> Self {
        let numbered = universe.min(u32::MAX as usize);
        Self {
            needed_by: vec![Vec::new(); numbered],
            refuted: Vec::new(),
        }
    }

    /// `node` does not hold. A node outside the universe names nothing.
    pub fn refute(&mut self, node: usize) {
        if let Some(node) = self.numbered(node) {
            self.refuted.push(node);
        }
    }

    /// `node` holds only if `needs` holds.
    ///
    /// A need outside the universe is one nothing can establish, so it refutes
    /// `node`: dropping the edge instead would let `node` hold on a requirement
    /// nobody checked.
    pub fn require(&mut self, node: usize, needs: usize) {
        let Some(node) = self.numbered(node) else {
            return;
        };
        match self.needed_by.get_mut(needs) {
            Some(dependants) => dependants.push(node),
            None => self.refuted.push(node),
        }
    }

    /// One flag per node: `true` when the node is in the greatest fixpoint.
    #[must_use]
    pub fn holding(&self) -> Vec<bool> {
        let universe = self.needed_by.len();
        let refuted = self.refuted.iter().copied();
        let fallen = propagate_bounded(universe, refuted, |node| {
            let dependants = self.needed_by.get(node as usize);
            dependants.into_iter().flatten().copied()
        });
        fallen.into_iter().map(|fell| !fell).collect()
    }

    /// `node` as the propagation numbers it, when it is in the universe.
    fn numbered(&self, node: usize) -> Option<u32> {
        (node < self.needed_by.len())
            .then(|| u32::try_from(node).ok())
            .flatten()
    }
}

/// [`Requirements`] over nodes the caller names by key.
#[derive(Debug, Clone)]
pub struct KeyedRequirements<K> {
    node_of: HashMap<K, usize>,
    system: Requirements,
}

impl<K: Copy + Eq + Hash> KeyedRequirements<K> {
    /// A system in which every one of `keys` holds unconditionally.
    pub fn over(keys: impl IntoIterator<Item = K>) -> Self {
        let mut node_of = HashMap::new();
        for key in keys {
            let next = node_of.len();
            node_of.entry(key).or_insert(next);
        }
        Self {
            system: Requirements::over(node_of.len()),
            node_of,
        }
    }

    /// `key` does not hold. A key outside the system names nothing.
    pub fn refute(&mut self, key: K) {
        if let Some(node) = self.node_of.get(&key) {
            self.system.refute(*node);
        }
    }

    /// `key` holds only if `needs` holds; nothing establishes a need outside the
    /// system, so it refutes `key`.
    pub fn require(&mut self, key: K, needs: K) {
        match (self.node_of.get(&key), self.node_of.get(&needs)) {
            (Some(node), Some(needed)) => self.system.require(*node, *needed),
            (Some(node), None) => self.system.refute(*node),
            (None, _) => {}
        }
    }

    /// The keys in the greatest fixpoint.
    #[must_use]
    pub fn holding(self) -> HashSet<K> {
        let holds = self.system.holding();
        self.node_of
            .into_iter()
            .filter_map(|(key, node)| holds.get(node).copied().unwrap_or(false).then_some(key))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::refine_greatest_fixpoint;
    use super::*;

    /// A system from adjacency: `needs[n]` lists what node `n` needs.
    fn system(needs: &[Vec<usize>], refuted: &[usize]) -> Requirements {
        let mut requirements = Requirements::over(needs.len());
        for (node, wanted) in needs.iter().enumerate() {
            for &need in wanted {
                requirements.require(node, need);
            }
        }
        for &node in refuted {
            requirements.refute(node);
        }
        requirements
    }

    /// The round-by-round engine, asked the same question.
    fn oracle(needs: &[Vec<usize>], refuted: &[usize]) -> Vec<bool> {
        refine_greatest_fixpoint(needs.len(), |node, active| {
            !refuted.contains(&node) && needs[node].iter().all(|&need| active[need])
        })
    }

    #[test]
    fn test_requirements_with_nothing_refuted_every_node_holds() {
        let needs = vec![vec![1], vec![2], vec![0]];
        assert_eq!(system(&needs, &[]).holding(), vec![true, true, true]);
    }

    #[test]
    fn test_requirements_empty_universe_answers_nothing() {
        assert!(Requirements::over(0).holding().is_empty());
    }

    #[test]
    fn test_requirements_refuted_node_falls_alone_when_nothing_needs_it() {
        let needs = vec![vec![], vec![], vec![]];
        assert_eq!(system(&needs, &[1]).holding(), vec![true, false, true]);
    }

    #[test]
    fn test_requirements_refutation_cascades_along_a_chain() {
        // 0 needs 1, 1 needs 2, 2 needs 3; 3 is refuted, 4 stands apart.
        let needs = vec![vec![1], vec![2], vec![3], vec![], vec![]];
        assert_eq!(
            system(&needs, &[3]).holding(),
            vec![false, false, false, false, true]
        );
    }

    #[test]
    fn test_requirements_refutation_does_not_climb_to_what_a_node_needs() {
        // 0 needs 1; refuting 0 leaves 1 standing.
        let needs = vec![vec![1], vec![]];
        assert_eq!(system(&needs, &[0]).holding(), vec![false, true]);
    }

    #[test]
    fn test_requirements_unrefuted_cycle_stands_and_a_refuted_one_falls_whole() {
        let cycle = vec![vec![1], vec![2], vec![0]];
        assert_eq!(system(&cycle, &[]).holding(), vec![true, true, true]);
        assert_eq!(system(&cycle, &[2]).holding(), vec![false, false, false]);
    }

    #[test]
    fn test_requirements_one_failed_need_among_several_is_enough() {
        // 0 needs both 1 and 2; only 2 is refuted.
        let needs = vec![vec![1, 2], vec![], vec![]];
        assert_eq!(system(&needs, &[2]).holding(), vec![false, true, false]);
    }

    #[test]
    fn test_requirements_need_outside_the_universe_refutes_the_node() {
        let mut requirements = Requirements::over(2);
        requirements.require(0, 7);
        requirements.require(1, 0);
        assert_eq!(requirements.holding(), vec![false, false]);
    }

    #[test]
    fn test_requirements_refuting_or_constraining_an_unknown_node_changes_nothing() {
        let mut requirements = Requirements::over(2);
        requirements.refute(9);
        requirements.require(9, 0);
        assert_eq!(requirements.holding(), vec![true, true]);
    }

    #[test]
    fn test_requirements_repeated_edges_and_refutations_are_idempotent() {
        let mut requirements = Requirements::over(3);
        for _ in 0..3 {
            requirements.require(0, 1);
            requirements.refute(2);
        }
        assert_eq!(requirements.holding(), vec![true, true, false]);
    }

    /// The size of the systems the exhaustive comparison enumerates.
    const NODES: usize = 4;

    /// The nodes whose bit is set in `mask`.
    fn members(mask: u32) -> Vec<usize> {
        (0..NODES).filter(|node| (mask >> node) & 1 == 1).collect()
    }

    /// The system `edges` encodes: one row of `NODES` bits per node, a set
    /// bit naming a node the row's owner needs.
    fn needs_encoded_by(edges: u32) -> Vec<Vec<usize>> {
        (0..NODES)
            .map(|node| members(edges >> (node * NODES)))
            .collect()
    }

    #[test]
    fn test_requirements_match_the_round_engine_on_every_small_system() {
        for edges in 0u32..(1 << (NODES * NODES)) {
            let needs = needs_encoded_by(edges);
            for subset in 0u32..(1 << NODES) {
                let refuted = members(subset);
                let solved = system(&needs, &refuted).holding();
                assert_eq!(solved, oracle(&needs, &refuted), "{needs:?} / {refuted:?}");
            }
        }
    }

    #[test]
    fn test_keyed_requirements_a_refuted_key_takes_its_dependants_down() {
        let mut system = KeyedRequirements::over(["cycle", "back", "root", "leaf"]);
        system.require("cycle", "back");
        system.require("back", "cycle");
        system.require("leaf", "root");
        system.refute("root");
        assert_eq!(system.holding(), HashSet::from(["cycle", "back"]));
    }

    #[test]
    fn test_keyed_requirements_a_need_outside_the_system_refutes() {
        let mut system = KeyedRequirements::over(["leaf", "alone"]);
        system.require("leaf", "unknown");
        system.refute("unknown");
        assert_eq!(system.holding(), HashSet::from(["alone"]));
    }
}
