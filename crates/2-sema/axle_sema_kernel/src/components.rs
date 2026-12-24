//! Connected components of an undirected relation, grown one link at a time.
//!
//! Entry: the linked pairs, in any order. Exit: for any key, the keys linked to
//! it through any chain; a key never linked is a component of its own.

use std::collections::{BTreeSet, HashMap};
use std::hash::Hash;
use std::mem;

/// The components of the links recorded so far.
#[derive(Debug)]
pub struct Components<K> {
    component: HashMap<K, usize>,
    /// The keys of each component; one merged into another is left empty.
    members: Vec<BTreeSet<K>>,
}

impl<K> Default for Components<K> {
    fn default() -> Self {
        Self {
            component: HashMap::new(),
            members: Vec::new(),
        }
    }
}

impl<K: Copy + Eq + Hash + Ord> Components<K> {
    /// Put `first` and `second` in one component.
    pub fn link(&mut self, first: K, second: K) {
        let first_index = self.component.get(&first).copied();
        let second_index = self.component.get(&second).copied();
        match (first_index, second_index) {
            (Some(a), Some(b)) if a == b => {}
            (Some(a), Some(b)) => {
                let moved = mem::take(&mut self.members[b]);
                for key in &moved {
                    self.component.insert(*key, a);
                }
                self.members[a].extend(moved);
            }
            (Some(a), None) => self.join(second, a),
            (None, Some(b)) => self.join(first, b),
            (None, None) => {
                let index = self.members.len();
                self.members.push(BTreeSet::new());
                self.join(first, index);
                self.join(second, index);
            }
        }
    }

    /// The component of `key`, `key` included.
    #[must_use]
    pub fn of(&self, key: K) -> BTreeSet<K> {
        match self.component.get(&key) {
            Some(index) => self.members[*index].clone(),
            None => BTreeSet::from([key]),
        }
    }

    /// Every component of two keys or more.
    pub fn linked(&self) -> impl Iterator<Item = &BTreeSet<K>> {
        self.members.iter().filter(|members| members.len() > 1)
    }

    fn join(&mut self, key: K, index: usize) {
        self.component.insert(key, index);
        self.members[index].insert(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_components_two_chains_linked_become_one() {
        let mut components = Components::default();
        components.link(1, 2);
        components.link(3, 4);
        components.link(2, 3);
        assert_eq!(components.of(4), BTreeSet::from([1, 2, 3, 4]));
        assert_eq!(components.linked().count(), 1);
    }

    #[test]
    fn test_components_an_unlinked_key_is_alone() {
        let mut components = Components::default();
        components.link(1, 1);
        assert_eq!(components.of(7), BTreeSet::from([7]));
        assert_eq!(components.linked().count(), 0);
    }
}
