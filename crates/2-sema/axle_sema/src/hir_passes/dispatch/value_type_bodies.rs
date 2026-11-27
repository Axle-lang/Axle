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

use std::collections::HashMap;

use axle_hir::{FunctionId, HirProgram, HirTypeDef, TypeId};

/// `(trait, method index, value type)` → the body the value type runs.
#[derive(Default)]
pub(super) struct ValueTypeBodies {
    bodies: HashMap<(TypeId, usize, TypeId), FunctionId>,
}

impl ValueTypeBodies {
    /// Read the table off `program`.
    pub(super) fn of(program: &HirProgram) -> Self {
        let mut bodies = HashMap::new();
        for (value, def) in &program.types {
            if !matches!(def, HirTypeDef::Struct { .. } | HirTypeDef::Enum { .. }) {
                continue;
            }
            for trait_id in program.value_type_trait_closure(*value) {
                let HirTypeDef::Trait { methods, .. } = program.type_def(trait_id) else {
                    continue;
                };
                for (index, method) in methods.iter().enumerate() {
                    let body = program
                        .resolve_value_method_fid(*value, &method.name)
                        .or_else(|| program.trait_default_impl_for(*value, &method.name));
                    if let Some(body) = body {
                        bodies.insert((trait_id, index, *value), body);
                    }
                }
            }
        }
        Self { bodies }
    }

    /// The body `value` runs for method `method_index` of `trait_id`.
    pub(super) fn get(
        &self,
        trait_id: TypeId,
        method_index: u32,
        value: TypeId,
    ) -> Option<FunctionId> {
        self.bodies
            .get(&(trait_id, method_index as usize, value))
            .copied()
    }
}
