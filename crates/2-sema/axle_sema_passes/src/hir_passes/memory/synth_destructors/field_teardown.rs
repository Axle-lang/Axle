//! What the destructor of an object does with each of its fields.
//!
//! ```text
//!                       ┌─► the destructor sema writes, and the tail of one the user wrote
//!  FieldTeardowns ──────┤
//!                       └─► a store that replaces the field, a constructor that throws
//! ```
//!
//! One table for both sides: a store that released a field some other way than its
//! destructor does would free what the object still owns, or keep what it lost.
//!
//! Entry: the payload decision is stamped (`HirProgram::set_field_payloads`), and the
//! destructor set is the one the asking pass acts on. Exit: how to release the field, or
//! `None` when the object owes it nothing.

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::{ElementOwnership, FieldSlot, SlotOwnership};

use axle_hir::program::{HirField, HirProgram};

use crate::hir_passes::memory::slot_tables::SlotTables;

use super::field_cleanup::{owned_field_cleanup, OwnedField};

/// The program, asked how the owner of a field releases it.
#[derive(Clone, Copy)]
pub(crate) struct FieldTeardowns<'a> {
    pub(crate) program: &'a HirProgram,
    /// What the slots of an array field hold.
    pub(crate) slots: SlotTables<'a>,
}

impl FieldTeardowns<'_> {
    /// How the owner of `field` releases it.
    pub(crate) fn of_slot(&self, field: FieldSlot) -> Option<OwnedField> {
        let declared = self.program.type_def(field.origin).declared_fields();
        self.of_declared(field, declared.get(field.index.index())?)
    }

    /// The fields of `owner` it releases itself, in the order they are declared.
    ///
    /// `fields` is the whole layout, the bases' first: what stands before `own_from` belongs
    /// to the ancestor's destructor, which releases it once.
    pub(super) fn of_own_fields(
        &self,
        owner: TypeId,
        fields: &[HirField],
        own_from: usize,
    ) -> Vec<OwnedField> {
        let own = FieldIndex::numbered(fields).skip(own_from);
        own.filter_map(|(index, declared)| {
            let field = FieldSlot {
                origin: owner,
                index,
            };
            self.of_declared(field, declared)
        })
        .collect()
    }

    fn of_declared(&self, field: FieldSlot, declared: &HirField) -> Option<OwnedField> {
        let owns_string = self.program.ownership_proofs.owns_string_field(field);
        let elements = self.elements_owned_by(field);
        let cleanup = owned_field_cleanup(&declared.ty, self.slots, elements, owns_string)?;
        Some(OwnedField {
            index: field.index,
            ty: declared.ty.clone(),
            cleanup,
        })
    }

    /// What an array in `field` owns of its slots.
    fn elements_owned_by(&self, field: FieldSlot) -> ElementOwnership {
        let owns_its_texts = self.program.owned_string_array_fields.contains(&field);
        let may_share_a_slot = self.program.ownership_proofs.slots_may_be_shared(field);
        ElementOwnership {
            strings: match owns_its_texts {
                true => SlotOwnership::Owned,
                false => SlotOwnership::Borrowed,
            },
            objects: match may_share_a_slot {
                true => SlotOwnership::Borrowed,
                false => SlotOwnership::Owned,
            },
            // No field proof reaches a `T[][]`'s inner buffers.
            buffers: SlotOwnership::Borrowed,
            // Nor who else awaits the tasks of a `Future<T>[]`.
            tasks: SlotOwnership::Borrowed,
        }
    }
}

#[cfg(test)]
#[path = "field_teardown_tests.rs"]
mod tests;
