//! The names that share one owned value, as the drop-flag candidates read them.
//!
//! Entry: the sets [`flag_candidates`](super::flag_candidates) found. Exit:
//! every set whose join partner survived, so a flag stands for a value all its
//! names agree on.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

/// One owned value and the names that alias it: a `let alias = owner;` names the
/// storage again without owing a release of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct OwnerSet {
    /// The binding whose initialiser delivers the storage.
    pub(in super::super) owner: LocalId,
    /// The bindings that copy the owner, directly or through one another.
    pub(in super::super) aliases: Vec<LocalId>,
    /// The owners whose value a statement `owner = source;` hands to this set's
    /// owner from that statement on.
    pub(in super::super) joined: Vec<LocalId>,
    /// The owner whose set this owner's value joins at its one store.
    pub(in super::super) adopted_by: Option<LocalId>,
    /// The members a store gives values of their own on some paths only,
    /// while the rest of the set keeps the shared one (`flag_candidates`).
    pub(in super::super) parted: Vec<LocalId>,
}

impl OwnerSet {
    /// The owner, then each alias, then each owner that joins later.
    pub(in super::super) fn members(&self) -> impl Iterator<Item = LocalId> + '_ {
        std::iter::once(self.owner)
            .chain(self.aliases.iter().copied())
            .chain(self.joined.iter().copied())
    }

    /// Whether any name besides the owner reads the value.
    pub(in super::super) fn has_aliases(&self) -> bool {
        !self.aliases.is_empty()
    }

    /// `sets` without the sets whose join lost a partner, to a fixpoint: a join
    /// is sound only while both owners it names are flagged, and a set that
    /// keeps a join whose other end is gone would share a value nobody guards.
    pub(in super::super) fn keep_joined_pairs(mut sets: Vec<OwnerSet>) -> Vec<OwnerSet> {
        loop {
            let owners: HashSet<LocalId> = sets.iter().map(|set| set.owner).collect();
            let before = sets.len();
            sets.retain(|set| {
                set.joined
                    .iter()
                    .chain(set.adopted_by.iter())
                    .all(|partner| owners.contains(partner))
            });
            if sets.len() == before {
                return sets;
            }
        }
    }
}
