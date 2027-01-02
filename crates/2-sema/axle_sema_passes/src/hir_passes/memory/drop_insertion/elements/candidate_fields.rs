//! The fields worth asking the element proof about: each declared array whose slots hold
//! something to release.
//!
//! Entry: the program and the types with a destructor. Exit: the slots of those fields,
//! each under the class that declares it.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::program::{HirProgram, HirTypeDef};

use crate::hir_passes::memory::slot_tables::SlotTables;

/// The array fields of `program` whose slots each release an object, or what a struct holds.
pub(super) fn candidate_fields(
    program: &HirProgram,
    destructors: &HashSet<TypeId>,
) -> HashSet<FieldSlot> {
    let traits = program.trait_ids();
    let slots = SlotTables {
        destructors,
        traits: &traits,
        types: &program.types,
        handle_classes: &program.stdlib_handle_classes,
    };
    let mut candidates = HashSet::new();
    for (origin, def) in &program.types {
        let Some(first_own) = first_own_field(program, def) else {
            continue;
        };
        let declared = FieldIndex::numbered(def.declared_fields());
        for (index, field) in declared.skip(first_own) {
            if slots.release_what_each_holds(&field.ty) {
                let origin = *origin;
                candidates.insert(FieldSlot { origin, index });
            }
        }
    }
    candidates
}

/// The place of the first field `def` declares itself, past those its base answers for.
/// `None` for a type whose fields no element store replaces.
fn first_own_field(program: &HirProgram, def: &HirTypeDef) -> Option<usize> {
    match def {
        HirTypeDef::Class {
            base: Some(base), ..
        } => Some(program.type_def(*base).declared_fields().len()),
        HirTypeDef::Class { base: None, .. } | HirTypeDef::Struct { .. } => Some(0),
        HirTypeDef::Exception { .. }
        | HirTypeDef::Enum { .. }
        | HirTypeDef::Trait { .. }
        | HirTypeDef::Alias { .. } => None,
    }
}
