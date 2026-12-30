//! The body a struct or enum runs for each method of a trait it names in its
//! header.
//!
//! A value type carries no `__type_id`, so a trait call on one has no row to
//! dispatch through: the dispatch table's entry for it is the unbox shim of its
//! trait box, which takes the box, not the value. A call through a type
//! parameter instantiated with the value type is sent instead to the method the
//! type declares, or to the trait default grafted onto it when it omits one.
//!
//! Entry: the program after instantiation, with every value type's methods and
//! grafts lowered. Exit: `(trait, method index, value type) → body` for every
//! contract method a value type answers.

use axle_hir_core::positions::TraitMethodIndex;

use axle_hir::program::{HirProgram, HirTypeDef};

use super::trait_slot::{TraitSlot, TraitSlotBodies};

impl TraitSlotBodies {
    /// The body each struct and enum runs for the methods of its traits.
    pub(super) fn of_value_types(program: &HirProgram) -> Self {
        let mut bodies = Self::default();
        for (value, def) in &program.types {
            if !matches!(def, HirTypeDef::Struct { .. } | HirTypeDef::Enum { .. }) {
                continue;
            }
            for trait_id in program.value_type_trait_closure(*value) {
                let HirTypeDef::Trait { methods, .. } = program.type_def(trait_id) else {
                    continue;
                };
                for (method, declared) in TraitMethodIndex::numbered(methods) {
                    let body = program.trait_slot_body(*value, trait_id, &declared.name);
                    let Some(body) = body else {
                        continue;
                    };
                    let slot = TraitSlot {
                        trait_id,
                        method,
                        receiver: *value,
                    };
                    bodies.insert(slot, body);
                }
            }
        }
        bodies
    }
}
