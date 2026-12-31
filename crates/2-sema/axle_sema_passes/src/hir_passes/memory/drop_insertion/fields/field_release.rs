//! What releases a displaced field value, and whether that release frees anything
//! another name still reads.
//!
//! An object, a buffer, a string or an enum payload is one allocation, and the
//! field's own proof ([`FieldEvidence`]) covers it. A struct is laid out in the
//! field, so its release is one release per field it owns, and each of them needs
//! that proof.
//!
//! Entry: the destructors are synthesised, and every body has been walked for the
//! evidence. Exit: the cleanup of an eligible field, or `None`.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::{FieldSlot, ReleaseShape};

use axle_hir::program::HirProgram;

use crate::hir_passes::memory::slot_tables::SlotTables;
use crate::hir_passes::synth_destructors::field_cleanup::OwnedField;
use crate::hir_passes::synth_destructors::field_teardown::FieldTeardowns;

use super::field_plan::FieldEvidence;

/// The release a store may give the value it displaces: the one the destructor gives the
/// field, where the proofs allow it.
pub(super) struct FieldReleases<'a> {
    program: &'a HirProgram,
    destructor_classes: HashSet<TypeId>,
    /// A `Trait[]` field's slots are released by the run-time dispatch the
    /// synthesised destructor emits, so its element type is read against these.
    traits: HashSet<TypeId>,
}

impl<'a> FieldReleases<'a> {
    pub(super) fn of(program: &'a HirProgram) -> Self {
        Self {
            program,
            destructor_classes: program.destructor_classes(),
            traits: program.trait_ids(),
        }
    }

    /// What the slots of a field's array hold, under these tables.
    fn slots(&self) -> SlotTables<'_> {
        SlotTables {
            destructors: &self.destructor_classes,
            traits: &self.traits,
            types: &self.program.types,
            handle_classes: &self.program.stdlib_handle_classes,
        }
    }

    /// The release of a value `field` alone holds, `None` when its type owns no
    /// allocation one owner frees, or when what a struct value holds may be named
    /// elsewhere.
    pub(super) fn of_field(
        &self,
        field: FieldSlot,
        evidence: &FieldEvidence,
    ) -> Option<OwnedField> {
        let release = self.by_its_destructor(field)?;
        let frees_only_its_own = match &release.cleanup {
            ReleaseShape::Value(value) => self.teardown_frees_only_its_own(*value, evidence),
            ReleaseShape::Array(_)
            | ReleaseShape::Object(_)
            | ReleaseShape::String
            | ReleaseShape::Enum(_) => true,
            // The count is `refcount_balance`'s to settle.
            ReleaseShape::Shared(_) | ReleaseShape::Weak => false,
            // No store releases the slots it displaces: any of them may have moved into
            // the array that replaces them, and nothing follows one slot.
            ReleaseShape::Slots(_) => false,
        };
        frees_only_its_own.then_some(release)
    }

    /// What gives back the count `field` holds, `None` when its type counts nothing.
    ///
    /// The count is the field's own, raised by the store or handed to it, so no proof about
    /// the other holders of the object is asked.
    pub(super) fn of_counted_field(&self, field: FieldSlot) -> Option<OwnedField> {
        let release = self.by_its_destructor(field)?;
        match &release.cleanup {
            ReleaseShape::Shared(_) | ReleaseShape::Weak => Some(release),
            ReleaseShape::Value(_)
            | ReleaseShape::Array(_)
            | ReleaseShape::Slots(_)
            | ReleaseShape::Object(_)
            | ReleaseShape::String
            | ReleaseShape::Enum(_) => None,
        }
    }

    /// `true` when the teardown of a displaced `struct_ty` value releases nothing
    /// another name still reads: the value has no copy, and each field it releases
    /// is the one holder of what it holds.
    ///
    /// ```text
    ///  s.kept = Pack { .. };     displaces the whole of
    ///                            Pack ─┬─ node ──► one object, released
    ///                                  └─ rows ──► one buffer, released
    ///  let n = s.kept.node;      `Pack.node` has a second name: refused
    /// ```
    ///
    /// A view an accessor returns (`return self.kept.node`) needs no rule here: it is
    /// read out of the outer field too, which is refused where a store can meet it.
    /// An array whose slots may have moved into the value replacing it is refused.
    ///
    /// A counted part is no obstacle, though a field holding one alone is refused: the
    /// value raised that count for itself, and nothing but its teardown gives it back.
    fn teardown_frees_only_its_own(&self, struct_ty: TypeId, evidence: &FieldEvidence) -> bool {
        let parts = self.program.type_def(struct_ty).declared_fields().len();
        let every_part_is_its_own = FieldIndex::first(parts).all(|index| {
            let part = FieldSlot {
                origin: struct_ty,
                index,
            };
            let Some(release) = self.by_its_destructor(part) else {
                return true;
            };
            let held_alone = evidence.has_one_holder(part);
            match &release.cleanup {
                ReleaseShape::Value(inner) => {
                    held_alone && self.teardown_frees_only_its_own(*inner, evidence)
                }
                ReleaseShape::Array(slots) => held_alone && !slots.releases_a_moved_element(),
                ReleaseShape::Slots(slots) => {
                    held_alone && !slots.value_release().releases_a_moved_element()
                }
                ReleaseShape::Object(_) | ReleaseShape::String | ReleaseShape::Enum(_) => {
                    held_alone
                }
                ReleaseShape::Shared(_) | ReleaseShape::Weak => true,
            }
        });
        evidence.is_never_copied(struct_ty) && every_part_is_its_own
    }

    /// What the destructor of `field`'s owner does with it.
    fn by_its_destructor(&self, field: FieldSlot) -> Option<OwnedField> {
        let teardowns = FieldTeardowns {
            program: self.program,
            slots: self.slots(),
        };
        teardowns.of_slot(field)
    }
}
