//! Premise 3 — the field's key names one field.
//!
//! [`HirFieldExpr::origin`] is the receiver's *static* type, not the class that
//! declares the field, so an inherited field reads as one key in the base's
//! methods and another in a subclass's. Rather than reconcile the two, a class
//! that has a base or is anyone's base is excluded outright — along with
//! generic templates, instantiations, stdlib-synthesised classes, and any class
//! owning a native function, whose body is not in the HIR and could store
//! anything.
//!
//! The native exclusion is keyed on the *property* — a function whose
//! `kind.class()` is this class and whose body is not present — rather than on
//! the class's `methods` list, which is one spelling of where such a function
//! is registered. A constructor, a destructor and a method all reach the same
//! `kind.class()`; only one of the three is obviously in `methods` at a glance.
//!
//! Entry: the frozen type and function tables. Exit: every field a scan may key
//! on, seeded [`Count::Unseen`].

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::TypeId;
use axle_hir_core::naming::Visibility;
use axle_hir_core::verdict::ClassOrigin;

use axle_hir::program::{HirField, HirProgram, HirTypeDef};

use super::scan::Count;
use super::FieldKey;

/// The dynamic-array fields of classes whose field keys are unambiguous.
///
/// "Every write is seen" is a claim about the program the scan walks. A user
/// program is whole — every module is merged before sema runs — but the
/// stdlib is compiled one module at a time, and its classes are `User` while
/// they are being built. A `pub` field of a stdlib class can be written from
/// another module, or from a user program, and neither write is in this
/// unit; a private field can be written only by the class's own methods,
/// which are. So under a stdlib build only private fields are candidates.
pub(super) fn candidates(program: &HirProgram) -> HashMap<FieldKey, Count> {
    let bases = program.base_class_ids();
    let mut opaque = program.classes_with_a_native_fn();
    opaque.extend(program.classes_reachable_from_a_native_fn());
    let mut out = HashMap::new();
    for (id, def) in program.class_like() {
        if !is_keyable_class(def, id, &bases, &opaque) {
            continue;
        }
        let Some(fields) = def.class_fields() else {
            continue;
        };
        for (index, field) in fields.iter().enumerate() {
            if field.ty.is_dynamic_array() && every_writer_is_in_this_unit(program, field) {
                out.insert(
                    FieldKey {
                        origin: id,
                        index: index as u32,
                    },
                    Count::Unseen,
                );
            }
        }
    }
    out
}

/// Whether every write to `field` is in the program the scan is given.
///
/// A user build merges every module before sema runs, so the scan sees the
/// whole program and the answer is yes for any field. A stdlib build compiles
/// one module at a time: a `pub` field can be written from another stdlib
/// module or from a user program, and neither write is in this unit, while a
/// private field can be written only by the declaring class's own methods,
/// which are.
///
/// The direction is the one the whole pass rests on — a write the scan does
/// not see leaves a stale, larger count and un-guards an overrun — so the
/// answer is no wherever it is not provably yes.
fn every_writer_is_in_this_unit(program: &HirProgram, field: &HirField) -> bool {
    if !program.is_stdlib_build {
        return true;
    }
    field.visibility == Visibility::Private
}

/// A plain, whole-program-visible user class: no base, nobody's base, not
/// generic in either direction, not synthesised, and out of reach of every
/// function whose body the scan cannot read.
fn is_keyable_class(
    def: &HirTypeDef,
    id: TypeId,
    bases: &HashSet<TypeId>,
    opaque: &HashSet<TypeId>,
) -> bool {
    let HirTypeDef::Class {
        base: None,
        type_params,
        type_args,
        template_id: None,
        facts,
        ..
    } = def
    else {
        return false;
    };
    facts.origin == ClassOrigin::User
        && type_params.is_empty()
        && type_args.is_empty()
        && !bases.contains(&id)
        && !opaque.contains(&id)
}
