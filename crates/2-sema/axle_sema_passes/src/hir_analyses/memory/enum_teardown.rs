//! Stamps what each enum releases when a value of it dies
//! ([`axle_hir::program::HirProgram::enum_teardowns`]).
//!
//! Entry invariant: `synth_destructors` has run, so an element type with a
//! destructor is known to have one. Exit invariant: every enum with an owning
//! payload has an entry, and an enum without one is a teardown codegen refuses.
//!
//! The slots of a `T[]` payload are the enum's to release: building the variant
//! moved the array in. The strings of a `string[]` are not, since nothing proves
//! the array was their owner; they stay, which leaks and never frees twice.

use std::collections::HashMap;

use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::ElementOwnership;

use axle_hir::program::{EnumTeardown, HirProgram, HirTypeDef};

use crate::hir_passes::memory::slot_tables::SlotTables;

/// Stamp the teardown of every enum that owns a payload.
pub(crate) fn run(program: &mut HirProgram) {
    let teardowns = teardowns_of(program);
    program.set_enum_teardowns(teardowns);
}

fn teardowns_of(program: &HirProgram) -> HashMap<TypeId, EnumTeardown> {
    let traits = program.type_ids_where(|def| matches!(def, HirTypeDef::Trait { .. }));
    let slots = SlotTables {
        destructors: &program.destructor_classes(),
        traits: &traits,
        types: &program.types,
        handle_classes: &program.stdlib_handle_classes,
    };
    program
        .types
        .iter()
        .filter_map(|(id, def)| {
            let HirTypeDef::Enum { variants, .. } = def else {
                return None;
            };
            let slots_of = |elem: &_| slots.cleanup_of(elem, ElementOwnership::owns_objects());
            Some((*id, EnumTeardown::of(variants, slots_of)?))
        })
        .collect()
}
