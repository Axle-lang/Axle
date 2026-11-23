//! The "assigned on every path" lattice: which keys a point has certainly
//! received, and how paths meeting at a join combine.
//!
//! Two checks ask this question over different keys — a local that has had a
//! value stored, a constructor field that has been written — and both must
//! answer the same way at a join: a key survives only if every path that can
//! reach the join established it. Writing the meet once keeps that rule from
//! drifting between them.
//!
//! The key type is the caller's (`Copy + Eq + Hash`); nothing here names an Axle
//! type. A path that cannot reach the join (it returned, threw, or jumped away)
//! is the caller's to leave out of the survivors; a join with no survivors is
//! the unreachable point, which [`MustAssigned::meet`] reports as a value rather
//! than inventing a state for it.
//!
//! Entry: the keys established so far. Exit: the keys established on all paths.

use std::collections::HashSet;
use std::hash::Hash;

use super::handler_entry::{HandlerEntry, HandlerLattice};

/// The keys assigned on every path reaching one program point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MustAssigned<K: Copy + Eq + Hash> {
    keys: HashSet<K>,
}

impl<K: Copy + Eq + Hash> Default for MustAssigned<K> {
    fn default() -> Self {
        Self::nothing_assigned()
    }
}

impl<K: Copy + Eq + Hash> MustAssigned<K> {
    /// The state before anything has been assigned.
    pub fn nothing_assigned() -> Self {
        Self {
            keys: HashSet::new(),
        }
    }

    /// The state in which exactly `keys` are assigned.
    pub fn of(keys: impl IntoIterator<Item = K>) -> Self {
        Self {
            keys: keys.into_iter().collect(),
        }
    }

    /// `key` is assigned from here on.
    pub fn assign(&mut self, key: K) {
        self.keys.insert(key);
    }

    /// Whether every path to this point assigned `key`.
    pub fn is_assigned(&self, key: &K) -> bool {
        self.keys.contains(key)
    }

    /// The state at a join of `survivors`: a key stays assigned only when every
    /// survivor assigned it. `None` when no path survives — the join is
    /// unreachable, and no state describes it.
    #[must_use]
    pub fn meet(survivors: Vec<Self>) -> Option<Self> {
        let mut states = survivors.into_iter();
        let mut merged = states.next()?;
        for state in states {
            merged.keys.retain(|key| state.keys.contains(key));
        }
        Some(merged)
    }
}

/// A *must* question: a raise can precede every assignment the protected block
/// makes, so a handler starts from the state before it. Errs toward refusing: a
/// key the block assigned before its first raising site is not counted.
impl<K: Copy + Eq + Hash> HandlerLattice for MustAssigned<K> {
    const HANDLER_ENTRY: HandlerEntry = HandlerEntry::StartOfTheBlock;

    fn merge(states: Vec<Self>) -> Option<Self> {
        Self::meet(states)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataflow::handler_entry::ProtectedBlock;

    #[test]
    fn test_handler_entry_of_must_assigned_is_the_state_before_the_block() {
        let before = MustAssigned::of([1u32]);
        let observed = ProtectedBlock {
            before: before.clone(),
            raising_sites: Some(vec![MustAssigned::of([1u32, 2])]),
            after_every_release: None,
        };
        assert_eq!(observed.handler_entry(), Ok(before));
    }

    #[test]
    fn test_meet_keeps_only_keys_every_survivor_assigned() {
        let both = MustAssigned::of([1u32, 2]);
        let only_one = MustAssigned::of([1u32]);
        let met = MustAssigned::meet(vec![both, only_one]).expect("two survivors");
        assert!(met.is_assigned(&1));
        assert!(!met.is_assigned(&2));
    }

    #[test]
    fn test_meet_without_survivors_is_unreachable() {
        assert_eq!(MustAssigned::<u32>::meet(Vec::new()), None);
    }

    #[test]
    fn test_meet_of_one_survivor_is_that_survivor() {
        let only = MustAssigned::of([7u32]);
        assert_eq!(MustAssigned::meet(vec![only.clone()]), Some(only));
    }
}
