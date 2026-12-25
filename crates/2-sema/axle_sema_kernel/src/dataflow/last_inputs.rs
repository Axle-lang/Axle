//! What each node of a repeated sweep was last visited under.
//!
//! A sweep that visits every node round after round repeats the visits whose
//! inputs are what they were. [`LastInputs`] remembers them and hands a node its
//! inputs only when they moved.
//!
//! Entry: per node and per round, everything the visit is about to read. Exit: the
//! inputs to visit it under, or `None` when the last visit already answers.

use std::collections::HashMap;
use std::hash::Hash;

/// The inputs each node was last visited under.
///
/// # Contract
/// A visit is a function of its node and of the inputs given here. An input left
/// out of `I` is a change the table cannot see, and the node keeps a stale answer.
pub struct LastInputs<N, I> {
    by_node: HashMap<N, I>,
}

impl<N, I> Default for LastInputs<N, I> {
    /// No node visited yet: each is visited the first time it is asked about.
    fn default() -> Self {
        Self {
            by_node: HashMap::new(),
        }
    }
}

impl<N: Eq + Hash + Copy, I: PartialEq> LastInputs<N, I> {
    /// The table of a sweep whose nodes were already visited, each under the inputs
    /// it is paired with.
    pub fn after(visits: impl IntoIterator<Item = (N, I)>) -> Self {
        Self {
            by_node: visits.into_iter().collect(),
        }
    }

    /// The inputs to visit `node` under, now recorded as its last ones, or `None`
    /// when it was last visited under equal ones.
    #[must_use = "the inputs are recorded as visited: dropping them loses the visit"]
    pub fn moved(&mut self, node: N, inputs: I) -> Option<&I> {
        match self.by_node.get(&node) == Some(&inputs) {
            true => None,
            false => {
                self.by_node.insert(node, inputs);
                self.by_node.get(&node)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NODE: u32 = 4;
    const OTHER: u32 = 5;

    #[test]
    fn test_moved_hands_a_node_never_visited_its_inputs() {
        let mut last = LastInputs::default();
        assert_eq!(last.moved(NODE, "a"), Some(&"a"));
    }

    #[test]
    fn test_moved_refuses_equal_inputs_until_they_change() {
        let mut last = LastInputs::default();
        assert!(last.moved(NODE, "a").is_some());
        assert_eq!(last.moved(NODE, "a"), None);
        assert_eq!(last.moved(NODE, "b"), Some(&"b"));
        assert_eq!(last.moved(NODE, "b"), None);
    }

    /// Going back to inputs seen two visits ago is a move: only the last visit is
    /// an answer that still stands.
    #[test]
    fn test_moved_compares_with_the_last_visit_alone() {
        let mut last = LastInputs::default();
        for inputs in ["a", "b", "a"] {
            assert_eq!(last.moved(NODE, inputs), Some(&inputs));
        }
    }

    #[test]
    fn test_moved_keeps_the_nodes_apart() {
        let mut last = LastInputs::default();
        assert!(last.moved(NODE, "a").is_some());
        assert_eq!(last.moved(OTHER, "a"), Some(&"a"));
    }

    #[test]
    fn test_after_counts_the_visits_made_before_the_sweep() {
        let mut last = LastInputs::after([(NODE, "a")]);
        assert_eq!(last.moved(NODE, "a"), None);
        assert_eq!(last.moved(OTHER, "a"), Some(&"a"));
    }
}
