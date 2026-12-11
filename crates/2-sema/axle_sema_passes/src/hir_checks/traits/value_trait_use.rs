//! E0605 — a trait with no implementors used as a value type.
//!
//! Trait dispatch (`HirCallTarget::TraitMethod`) selects the concrete body by
//! the receiver's runtime `__type_id`, reading the row from
//! `program.trait_dispatch_rows[(trait, class)]` — or, for a primitive / boxed
//! receiver, from `impl_methods` / `trait_box_rows`. A trait that no
//! class, primitive, or box implements has none of those rows, so a value
//! typed as that trait can never be dispatched: codegen would reach an empty
//! dispatch table and ICE. This read-only pass rejects every value-position
//! use (parameter / field / return / local) of such a trait with E0605.
//!
//! Entry/exit: runs after `hir_analyses::trait_dispatch_rows::run` (which fills
//! `program.trait_dispatch_rows`), so the three implementor surfaces are final; it
//! only pushes diagnostics, never mutating the program.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::program::{HirProgram, HirTypeDef};

use crate::error::SemanticError;
use crate::hir_checks::harness;

/// Flag every value-position use of a trait that has zero implementors.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let mut flagged: HashSet<TypeId> = HashSet::new();
    harness::for_each_user_function(program, errors, |f, errors| {
        // A carried-body stdlib collection internal carries trait-typed
        // signatures whose implementor legitimately lives in another unit —
        // not a user value use that reaches a local dispatch table, so it
        // never ICEs here. (The harness already skips `is_native`.)
        if f.carried_body {
            return;
        }
        for p in &f.params {
            consider(program, &p.ty, p.span, &mut flagged, errors);
        }
        consider(program, &f.return_type, f.span, &mut flagged, errors);
        for l in &f.locals {
            consider(program, &l.ty, l.span, &mut flagged, errors);
        }
    });
    for (_, def) in &program.types {
        let (HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. }
        | HirTypeDef::Struct { fields, .. }) = def
        else {
            continue;
        };
        for field in fields {
            consider(program, &field.ty, field.span, &mut flagged, errors);
        }
    }
}

/// Push E0605 once for a trait-typed value position whose trait has no
/// implementor: the value itself, an array of it, or a type argument of the
/// generic instance holding it. A non-trait type, or a trait with at least one
/// dispatch row, is left untouched. The `flagged` set keeps the diagnostic to one per
/// offending trait (the first value use carries it).
fn consider(
    program: &HirProgram,
    ty: &HirType,
    span: axle_diagnostics::Span,
    flagged: &mut HashSet<TypeId>,
    errors: &mut Vec<SemanticError>,
) {
    let Some(id) = ty.peel_class_id_through_array() else {
        return;
    };
    // An instance names the trait in its arguments: `ArrayList<Shape>` stores
    // `Shape` values, and its carried body dispatches on them.
    if let HirTypeDef::Class { type_args, .. } = program.type_def(id) {
        for arg in type_args {
            consider(program, arg, span, flagged, errors);
        }
        return;
    }
    if !matches!(program.type_def(id), HirTypeDef::Trait { .. }) {
        return;
    }
    if program.trait_has_implementor(id) {
        return;
    }
    if !flagged.insert(id) {
        return;
    }
    let name = program.type_def(id).name().to_owned();
    errors.push(SemanticError::trait_no_implementors(&name, span));
}
