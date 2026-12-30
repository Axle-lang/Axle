//! Whose storage a store gives a name, and which names hold a loan the walk
//! cannot follow.
//!
//! Entry: a stored value, or the scan's notes once the body is read. Exit: the
//! owner of the value, or the names that must release nothing without a flag.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, StorageOrigin};

use axle_sema_facts::ownership::provenance::Premises;

use super::Scan;
use crate::hir_passes::memory::drop_insertion::bindings::flag_candidates::parted::StoredOwner;

impl Scan<'_> {
    /// Note `target = value;` against the choices made so far.
    ///
    /// A name a store chooses may be declared outside the loop the store sits in, and
    /// then lives on to the next turn: the stores written above it count too.
    pub(super) fn note_store_under_a_choice(&mut self, target: LocalId, value: &HirExpr) {
        if self.chosen.contains(&target) {
            self.stored_under_a_choice.insert(target);
        }
        for name in value.locals_chosen() {
            if name == target {
                continue;
            }
            self.chosen.insert(name);
            if self.stores.contains_key(&name) {
                self.stored_under_a_choice.insert(name);
            }
        }
    }

    /// Whose storage a store of `value` gives its target.
    pub(super) fn owner_of_stored(&self, value: &HirExpr) -> StoredOwner {
        if self.delivers_owned_storage(value) {
            return StoredOwner::ThisBody;
        }
        let leaves = value.value_leaves_through_casts();
        let read_off_no_local = leaves.iter().all(|leaf| {
            let origin = leaf.storage_origin();
            matches!(
                origin,
                StorageOrigin::ParamRead(_) | StorageOrigin::Projection
            ) && leaf.locals_mentioned().is_empty()
        });
        match read_off_no_local {
            true => StoredOwner::Outside,
            false => StoredOwner::PerhapsAnotherName,
        }
    }

    /// `true` when `value` may be storage somebody else releases.
    pub(super) fn may_name_existing_storage(&self, value: &HirExpr) -> bool {
        let releasable = self.types.admits(&value.ty);
        let leaves = value.value_leaves_through_casts();
        releasable
            && leaves
                .into_iter()
                .filter(|leaf| !leaf.leaves_join())
                .any(|leaf| self.results.provenance_of(leaf).may_have_another_holder())
    }

    /// The locals a store gives a loan where the walk cannot follow it: under a
    /// branch, in a loop, or inside an expression.
    pub(super) fn lent_on_some_paths(&self) -> Vec<LocalId> {
        let follows_the_store = |local: &LocalId| {
            self.declared_at
                .get(local)
                .is_some_and(|depth| self.store_splits_the_value(*local, *depth))
        };
        self.loans
            .iter()
            .copied()
            .filter(|local| !follows_the_store(local))
            .collect()
    }
}
