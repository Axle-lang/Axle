//! A member of an alias set stored into where the split cannot follow it:
//! under a branch, in a loop, or once in the owner's block and again
//! elsewhere.
//!
//! Such a store gives the name a value of its own on the paths that run it
//! and leaves it on the shared value on the others, so no walk position says
//! which value the name holds at a later exit. The shared value is released by
//! a name that never leaves it, and the member's own values by a flag of their
//! own, clear exactly when the name holds one (`bindings::split_store`). Where
//! the member leaves, the mark reads that flag to set the flag of the value
//! that leaves (`Walker::value_selected_mark`).
//!
//! The member is served when every store into it delivers storage this body
//! owns, or, for a member that never leaves, storage a parameter reaches (its
//! flag then stays set, and the exit frees nothing), no exit value names storage of its set, and it leaves only through
//! doors the walk marks, never by a `drop` and never inside a value the exit's
//! releases may run ahead of (a returned value other than a primitive, a thrown
//! one): a mark there would run after the release it decides. An array whose
//! slots own storage is left out: the name that holds the shared value is not
//! the proven owner of its slots, so its release would free the buffer and
//! leave them.
//!
//! In a machine a member stored into in the owner's own block parts too,
//! where any other body splits the value (`Scan::with_parted`).
//!
//! Entry: the facts the scan gathered in visit order. Exit: whether a member
//! parts from its set's value.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;

use super::scan::{Departures, Scan};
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
    /// The locals some store hands a value another name of the body may own.
    stores_of_other_names: HashSet<LocalId>,
    /// The locals some store hands a value owned outside the body.
    stores_from_outside: HashSet<LocalId>,
    /// The locals an exit value that may name storage mentions.
    named_by_an_exit: HashSet<LocalId>,
    /// The locals a value the exit's releases may run ahead of mentions: a
    /// returned value other than a primitive, which `Walker::handle_return`
    /// evaluates ahead of them, and a thrown one. A block's tail is always
    /// evaluated into a temporary first.
    read_after_the_releases: HashSet<LocalId>,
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
                .is_some_and(|elem| !elem.is_primitive_or_void());
        if slots_own_storage {
            self.slot_owning.insert(local);
        }
    }

    /// A store into `target`, of a value `owner` releases.
    pub(super) fn note_store(&mut self, target: LocalId, owner: StoredOwner) {
        self.first_store_at.entry(target).or_insert(self.seq);
        match owner {
            StoredOwner::ThisBody => {}
            StoredOwner::Outside => {
                self.stores_from_outside.insert(target);
            }
            StoredOwner::PerhapsAnotherName => {
                self.stores_of_other_names.insert(target);
            }
        }
    }

    /// `value` leaves the body: a `return` value or the body's tail. A value
    /// that cannot name storage keeps nothing it reads alive.
    pub(super) fn note_exit_value(&mut self, value: &HirExpr) {
        if !value.ty.is_primitive_or_void() {
            self.named_by_an_exit.extend(value.locals_mentioned());
        }
    }

    /// `value` is returned, or thrown when `exit` says so: the exit's releases
    /// may run before it is evaluated.
    pub(super) fn note_value_leaving_by(&mut self, value: &HirExpr, exit: ValueExit) {
        let after_the_releases = match exit {
            ValueExit::Return => !value.ty.is_value_primitive(),
            ValueExit::Throw => true,
        };
        if after_the_releases {
            self.read_after_the_releases
                .extend(value.locals_mentioned());
        }
    }
}

/// Who releases the value a store gives its target.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StoredOwner {
    /// This body, through the target: a fresh allocation, a handed-over result.
    ThisBody,
    /// Whoever holds the parameter the value was read from.
    Outside,
    /// Perhaps another name of the body, whose flag a departure of the target
    /// would have to set.
    PerhapsAnotherName,
}

/// Where the release of one value may sit over its life.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReleaseSlot {
    /// A body whose frame this walk owns: the release may pass from one name
    /// to another, as the split of a shared value hands it to a snapshot.
    MayMove,
    /// A machine: a cancel tears the frame down through a descriptor
    /// fixed at compile time, which names one frame slot per value, so the
    /// release stays with the name that holds it from the declaration on.
    StaysPut,
}

/// The statement a value leaves the frame by.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ValueExit {
    /// A `return`.
    Return,
    /// A `throw`.
    Throw,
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
        let leaves = departures.all.contains(&member) || self.moves_anywhere.contains_key(&member);
        let marked_before_the_releases = match leaves {
            true => !facts.read_after_the_releases.contains(&member),
            false => true,
        };
        let leaves_by_doors_alone =
            marked_before_the_releases && !self.dropped_at.contains_key(&member);
        let lends_only_what_stays = !leaves || !facts.stores_from_outside.contains(&member);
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
        leaves_by_doors_alone
            && copied_before
            && unjoined
            && kept_by_no_exit
            && lends_only_what_stays
            && !facts.stores_of_other_names.contains(&member)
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
        let stored = set
            .members()
            .any(|member| self.stores.contains_key(&member));
        let departs = set.members().any(|member| {
            departures.all.contains(&member) || self.dropped_at.contains_key(&member)
        });
        set.has_aliases() && stored && departs && !self.parting.slot_owning.contains(&set.owner)
    }

    /// `set` with the members that part from its value: among those the split
    /// does not serve and, in a machine, among every member stored into.
    ///
    /// A split hands the old value's release from the name to a snapshot at
    /// the store, so before it the value sits in the name's frame slot and
    /// after it in the snapshot's, and a cancel's teardown names one slot per
    /// value. Parting hands the release to the hidden name at the declaration,
    /// before any suspension, where it stays. A member parting refuses keeps
    /// the split, as it does in any other body.
    pub(super) fn with_parted(&self, mut set: OwnerSet, departures: Departures<'_>) -> OwnerSet {
        let Some(owner_depth) = self.declared_at.get(&set.owner).copied() else {
            return set;
        };
        if !set.has_aliases() || self.parting.slot_owning.contains(&set.owner) {
            return set;
        }
        set.parted = set
            .members()
            .filter(|member| self.stores.contains_key(member))
            .filter(|member| match self.release_slot {
                ReleaseSlot::StaysPut => true,
                ReleaseSlot::MayMove => !self.store_splits_the_value(*member, owner_depth),
            })
            .filter(|member| self.parts_from_the_value(&set, *member, owner_depth, departures))
            .collect();
        set
    }
}
