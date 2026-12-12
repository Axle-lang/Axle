//! The degenerate case: a class that declares a dangling-owner field and has
//! no constructor at all, so nothing was ever walked.

use axle_hir_core::verdict::ClassOrigin;

use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::query::indices::TypeIndices;

use super::fields::required_fields;
use crate::error::SemanticError;

/// Report every class that declares a dangling-owner field and no constructor
/// to assign it.
///
/// The constructor index is [`TypeIndices::compute`]'s — the same one
/// `hir_analyses::zero_init` reads to decide whether the instance is zeroed, so
/// the two cannot disagree about what "has a constructor" means.
///
/// Only `Class` and `Exception` are considered. A `struct` has no constructors
/// by design — it is built by a brace literal naming every field — and a class
/// synthesised from stdlib metadata carries its constructor in the stdlib build,
/// not here.
pub(super) fn report_classes_with_no_constructor(
    program: &HirProgram,
    errors: &mut Vec<SemanticError>,
) {
    let indices = TypeIndices::compute(program);
    for (id, def) in program.types.iter() {
        if !declared_here(def) {
            continue;
        }
        if indices.constructors.contains_key(id) {
            continue;
        }
        let name = program.type_def(*id).name().to_owned();
        for rf in required_fields(program, *id) {
            errors.push(SemanticError::class_field_never_initialised(
                &name, &rf.name, &rf.ty, rf.span,
            ));
        }
    }
}

/// Whether `def` is a class this compilation declares — the only kind the
/// no-constructor rule speaks about.
fn declared_here(def: &HirTypeDef) -> bool {
    match def {
        HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } => def
            .class_facts()
            .is_none_or(|f| matches!(f.origin, ClassOrigin::User)),
        HirTypeDef::Struct { .. }
        | HirTypeDef::Trait { .. }
        | HirTypeDef::Enum { .. }
        | HirTypeDef::Alias { .. } => false,
    }
}
