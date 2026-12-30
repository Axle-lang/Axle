//! What the program's type table says a holder owes the values it owns: the
//! slots of an array it owns whole, the payloads of an enum.
//!
//! Entry: a complete type table and an index of the destructors the asking pass
//! will act on. Exit: a verdict; nothing is written.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{ElementClassFacts, HirType};
use axle_hir_core::verdict::{ArrayElementCleanup, ElementOwnership};

use crate::program::{self, EnumTeardown, HirProgram, HirTypeDef};
use crate::query::destructors::DtorIndex;

impl HirProgram {
    /// What a value of `enum_ty` releases when it dies, `None` for a type that is
    /// not an enum or owns nothing.
    ///
    /// [`HirProgram::enum_teardowns`] is this answer once the destructors are
    /// settled; a pass that runs before asks with the index it holds.
    pub fn derive_enum_teardown(
        &self,
        enum_ty: TypeId,
        destructors: &DtorIndex,
    ) -> Option<EnumTeardown> {
        let HirTypeDef::Enum { variants, .. } = self.try_type_def(enum_ty)? else {
            return None;
        };
        EnumTeardown::of(variants, |elem| self.owned_slot_release(elem, destructors))
    }

    /// What one slot of an array is owed when its `elem` is an object the array
    /// owns. A `string` stays: nothing proves the array was its owner, which leaks
    /// and never frees twice.
    pub fn owned_slot_release(
        &self,
        elem: &HirType,
        destructors: &DtorIndex,
    ) -> ArrayElementCleanup {
        ArrayElementCleanup::classify_with_facts(
            elem,
            ElementClassFacts {
                has_dtor: |class| destructors.contains(class),
                is_trait: |id| self.is_trait(id),
                is_heap_class: |id| {
                    program::is_heap_class(&self.types, &self.stdlib_handle_classes, id)
                },
                is_struct_value: |id| program::is_struct_value(&self.types, id),
            },
            ElementOwnership::owns_objects(),
        )
    }
}
