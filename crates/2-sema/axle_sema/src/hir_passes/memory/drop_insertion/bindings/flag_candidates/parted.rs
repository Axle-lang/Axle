//! A member of an alias set stored into where the split cannot follow it:
//! under a branch, in a loop, or once in the owner's block and again
//! elsewhere.
//!
//! Such a store gives the name a value of its own on the paths that run it
//! and leaves it on the shared value on the others, so no walk position says
//! which value the name holds at a later exit. The member is served when it
//! never takes part in what decides that: it never leaves, no exit value
//! names a member of its set, and every store into it delivers storage this
//! body owns. Then the shared value is released by a name that never leaves
//! it, and the member's own values by a flag of their own, clear exactly when
//! the name holds one (`bindings::split_store`). An array whose slots own
//! storage is left out: the name that holds the shared value is not the
//! proven owner of its slots, so its release would free the buffer and leave
//! them.
//!
//! Entry: the facts the scan gathered in visit order. Exit: whether a member
//! parts from its set's value.

use std::collections::{HashMap, HashSet};

use axle_hir::{HirExpr, HirType, LocalId};

use super::scan::{Departures, Scan, Suspension};
use crate::hir_passes::memory::drop_insertion::bindings::owner_set::OwnerSet;

/// What the scan notes, in visit order, for the members that may part.
#[derive(Default)]
pub(super) struct PartingFacts {
    /// How many statements the visit has entered so far.
    seq: usize,
    /// The statement count at each `let`.
    declared_at: HashMap<LocalId, usize>,
    /// The statement count at the first store into each local.
    first_store_at: HashMap<LocalId, usize>,
    /// The locals some store hands a value this body does not solely own.
    foreign_stores: HashSet<LocalId>,
    /// The locals an exit value that may name storage mentions.
    named_by_an_exit: HashSet<LocalId>,
    /// The `let`s of an array whose slots own storage.
    slot_owning: HashSet<LocalId>,
}

impl PartingFacts {
    /// A statement is entered.
    pub(super) fn enter_statement(&mut self) {
        self.seq += 1;
    }

    /// `local`, of type `ty`, is declared at the current statement.
    pub(super) fn note_declaration(&mut self, local: LocalId, ty: &HirType) {
        self.declared_at.insert(local, self.seq);
        let array = ty.peel_nullable();
        let slots_own_storage = array.is_dynamic_array()
            && array
                .array_element()
                .is_some_and(|elem| !elem.names_no_storage());
        if slots_own_storage {
            self.slot_owning.insert(local);
        }
    }

    /// A store into `target`, of a value this body owns or not.
    pub(super) fn note_store(&mut self, target: LocalId, owned: bool) {
        self.first_store_at.entry(target).or_insert(self.seq);
        if !owned {
            self.foreign_stores.insert(target);
        }
    }

    /// `value` leaves the body: a `return` value or the body's tail. A value
    /// that cannot name storage keeps nothing it reads alive.
    pub(super) fn note_exit_value(&mut self, value: &HirExpr) {
        if !value.ty.names_no_storage() {
            self.named_by_an_exit.extend(value.locals_mentioned());
        }
    }
}

impl Scan<'_> {
    /// `true` when `member` of `set` can take values of its own on some paths
    /// while the rest of the set keeps the shared one, as the module
    /// documentation lays out.
    ///
    /// Every alias must be a `let` of the owner's block written before the
    /// first store into `member`: a copy made after it, or made again by a
    /// loop, could name either value, and its departure would set the wrong
    /// flag.
    pub(super) fn parts_from_the_value(
        &self,
        set: &OwnerSet,
        member: LocalId,
        owner_depth: usize,
        departures: Departures<'_>,
    ) -> bool {
        let facts = &self.parting;
        let Some(first_store) = facts.first_store_at.get(&member) else {
            return false;
        };
        let stays = !departures.all.contains(&member)
            && !self.dropped_at.contains_key(&member)
            && !self.call_moves_anywhere.contains_key(&member);
        let copied_before = set.aliases.iter().all(|alias| {
            let in_the_owners_block = self.declared_at.get(alias) == Some(&owner_depth);
            let earlier = facts
                .declared_at
                .get(alias)
                .is_some_and(|declared| declared < first_store);
            in_the_owners_block && earlier
        });
        let unjoined = set.joined.is_empty() && set.adopted_by.is_none();
        let kept_by_no_exit = set
            .members()
            .all(|named| !facts.named_by_an_exit.contains(&named));
        stays
            && copied_before
            && unjoined
            && kept_by_no_exit
            && !facts.foreign_stores.contains(&member)
            && !self.loop_inits.contains(&member)
    }

    /// `true` when a store gives one name of `set` a value of its own while
    /// the others keep the shared one, and only flags can keep the two apart:
    /// a member parts from the value, or the value departs through some name.
    /// A set nothing departs from is left to the reclaim of the displaced
    /// value, which hands it to a surviving name.
    pub(super) fn a_store_parts_the_names(
        &self,
        set: &OwnerSet,
        departures: Departures<'_>,
    ) -> bool {
        if !set.parted.is_empty() {
            return true;
        }
        if self.suspension == Suspension::AcrossAwaits {
            return false;
        }
        let stored = set
            .members()
            .any(|member| self.stores.contains_key(&member));
        let departs = set.members().any(|member| {
            departures.all.contains(&member) || self.dropped_at.contains_key(&member)
        });
        set.has_aliases() && stored && departs && !self.parting.slot_owning.contains(&set.owner)
    }

    /// `set` with the members that part from its value, among those the split
    /// does not serve.
    pub(super) fn with_parted(&self, mut set: OwnerSet, departures: Departures<'_>) -> OwnerSet {
        let Some(owner_depth) = self.declared_at.get(&set.owner).copied() else {
            return set;
        };
        let suspends = self.suspension == Suspension::AcrossAwaits;
        if suspends || !set.has_aliases() || self.parting.slot_owning.contains(&set.owner) {
            return set;
        }
        set.parted = set
            .members()
            .filter(|member| self.stores.contains_key(member))
            .filter(|member| !self.store_splits_the_value(*member, owner_depth))
            .filter(|member| self.parts_from_the_value(&set, *member, owner_depth, departures))
            .collect();
        set
    }
}
