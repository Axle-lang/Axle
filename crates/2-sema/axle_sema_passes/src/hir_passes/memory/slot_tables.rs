//! What a slot of an array is owed, asked of the program's type tables.
//!
//! One door for every pass that writes or proves a release of array slots: the
//! exits of a local, the destructor of a field, the proof that a field owns what
//! its slots hold. Two of them reading the tables apart would let a destructor
//! release a slot the proof never covered.
//!
//! Entry: the type table is complete and the destructor set is the one the asking
//! pass will act on. Exit: a verdict on the slot, nothing written.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{ArraySize, ElementClassFacts, HirType};
use axle_hir_core::verdict::{
    ArrayElementCleanup, ElementOwnership, InlineSlots, SlotContent, SlotOwnership,
};

use axle_hir::program::{self, HirTypeDef};

/// The program's type tables, asked what the slots of a declared array hold.
#[derive(Clone, Copy)]
pub(crate) struct SlotTables<'a> {
    /// The classes and structs that carry a destructor, or are about to.
    pub(crate) destructors: &'a HashSet<TypeId>,
    /// Every type that names a trait: such an element owes a teardown too,
    /// dispatched on the slot's runtime tag.
    pub(crate) traits: &'a HashSet<TypeId>,
    /// The program's type table, to tell a heap class from a value type.
    pub(crate) types: &'a [(TypeId, HirTypeDef)],
    /// Every stdlib class whose value is a registry index rather than an
    /// address ([`axle_hir::program::HirProgram::stdlib_handle_classes`]): a slot
    /// of one is not a heap object and must not be freed.
    pub(crate) handle_classes: &'a HashSet<TypeId>,
}

impl SlotTables<'_> {
    /// The release each slot holding an `elem` is owed, under what `owns` says
    /// the array may release.
    pub(crate) fn cleanup_of(&self, elem: &HirType, owns: ElementOwnership) -> ArrayElementCleanup {
        ArrayElementCleanup::classify_with_facts(
            elem,
            ElementClassFacts {
                has_dtor: |class| self.destructors.contains(&class),
                is_trait: |id| self.traits.contains(&id),
                is_heap_class: |id| program::is_heap_class(self.types, self.handle_classes, id),
                is_struct_value: |id| program::is_struct_value(self.types, id),
            },
            owns,
        )
    }

    /// The slots a static `T[N]` lays out where it lies, when each owes a release under
    /// what `owns` says. The rows of a `T[N][M]` are laid out in turn.
    ///
    /// Withheld evidence withholds counted handles too: nothing says these slots took a
    /// count of their own. The texts of such an array are the analysis of strings' own.
    pub(crate) fn inline_slots(&self, ty: &HirType, owns: ElementOwnership) -> Option<InlineSlots> {
        let HirType::Array {
            size: ArraySize::Static(count),
            elem,
        } = ty
        else {
            return None;
        };
        if owns.objects == SlotOwnership::Borrowed {
            return None;
        }
        let content = match elem.is_static_array() {
            true => SlotContent::Row(Box::new(self.inline_slots(elem, owns)?)),
            false => SlotContent::Value(self.release_in_place(elem, owns)?),
        };
        Some(InlineSlots {
            element: elem.as_ref().clone(),
            count: *count,
            content,
        })
    }

    /// The release of an `elem` that lies in a slot of a `T[N]`, when it owes one.
    fn release_in_place(
        &self,
        elem: &HirType,
        owns: ElementOwnership,
    ) -> Option<ArrayElementCleanup> {
        let release = self.cleanup_of(elem, owns);
        let owes = !matches!(
            release,
            ArrayElementCleanup::None | ArrayElementCleanup::FreeString
        );
        owes.then_some(release)
    }
}
