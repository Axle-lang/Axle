//! The id table the parameter-ABI classification resolves once per program.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;

use axle_hir::program::{HirProgram, HirTypeDef};

use super::param_carries_pointer;

/// The id sets the ABI classification reads, resolved once per program.
///
/// They travel together through every predicate in the parent module — a type's
/// ABI shape is not decided by the type alone, and each set answers one part of
/// that: which `User` ids are reference types, which are stdlib handles (an
/// `i64`, not a pointer), and which a `T | null` has to carry as the tagged
/// pair. Grouped so a fourth question does not become a fourth positional
/// argument, and so no caller can pass them in the wrong order.
pub(crate) struct AbiTypeIds {
    /// `User` ids whose definition is a reference type at a parameter
    /// boundary ([`axle_hir::program::HirTypeDef::param_abi_is_pointer`]) — a class, an
    /// exception or a trait — minus the handle classes, whose runtime value is
    /// an `i64`.
    pub(crate) class_ptr: HashSet<TypeId>,
    /// `User` ids whose runtime value is an opaque `i64` handle.
    pub(crate) handle: HashSet<TypeId>,
    /// `User` ids a `T | null` carries as `{ present, value }` — see
    /// [`axle_hir_core::ty::nullable::is_tagged`].
    pub(crate) tagged_nullable: HashSet<TypeId>,
    /// `User` ids of value types (a struct, an enum, an alias) with a pointer
    /// inside, which a by-value parameter hands to the callee as a sibling of
    /// its other pointers. See [`param_carries_pointer`].
    pub(crate) value_carrying_pointer: HashSet<TypeId>,
}

impl AbiTypeIds {
    /// Resolve every set from `program`.
    pub(crate) fn of(program: &HirProgram) -> Self {
        let handle = program.stdlib_handle_classes.clone();
        let mut ids = Self {
            class_ptr: pointer_class_ids(program, &handle),
            handle,
            tagged_nullable: program.tagged_nullable_user_ids(),
            value_carrying_pointer: HashSet::new(),
        };
        ids.settle_value_types_carrying_pointer(program);
        ids
    }

    /// Fill [`Self::value_carrying_pointer`] to a fixpoint: a value type nested
    /// inside another carries its pointer outward, so one round is not enough.
    ///
    /// Each round only adds ids, and the set is bounded by the type table, so
    /// the loop ends.
    fn settle_value_types_carrying_pointer(&mut self, program: &HirProgram) {
        loop {
            let mut grew = false;
            for (id, def) in &program.types {
                if self.value_carrying_pointer.contains(id) {
                    continue;
                }
                let carries = match def {
                    HirTypeDef::Struct { fields, .. } => {
                        fields.iter().any(|f| param_carries_pointer(&f.ty, self))
                    }
                    HirTypeDef::Enum { variants, .. } => variants
                        .iter()
                        .flat_map(|v| &v.fields)
                        .any(|ty| param_carries_pointer(ty, self)),
                    HirTypeDef::Alias { target, .. } => param_carries_pointer(target, self),
                    HirTypeDef::Class { .. }
                    | HirTypeDef::Exception { .. }
                    | HirTypeDef::Trait { .. } => false,
                };
                if carries {
                    self.value_carrying_pointer.insert(*id);
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
    }
}

/// The `User` ids that cross the parameter boundary by address: every
/// definition [`axle_hir::program::HirTypeDef::param_abi_is_pointer`] answers `true`
/// for — a class, an exception or a trait — minus the stdlib handle classes,
/// whose runtime value is an `i64` rather than an address.
///
/// The verdict is read, never re-derived. A local `Class | Exception` list is
/// a second classification: it under-counts a trait's pointer, and
/// [`param_carries_pointer`] turns an under-count into `noalias` on a pointer
/// that has a live sibling. Reading the door keeps this one in step with
/// codegen and with the definition it belongs to.
fn pointer_class_ids(program: &HirProgram, handle_ids: &HashSet<TypeId>) -> HashSet<TypeId> {
    program
        .types
        .iter()
        .filter_map(|(id, def)| {
            (def.param_abi_is_pointer() && !handle_ids.contains(id)).then_some(*id)
        })
        .collect()
}
