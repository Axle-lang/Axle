//! E0605 — a trait with no implementors used as a value type.
//!
//! Trait dispatch (`HirCallTarget::TraitMethod`) selects the concrete body by
//! the receiver's runtime `__type_id`, reading the row from
//! `program.trait_dispatch_rows[(trait, class)]` — or, for a primitive / boxed
//! receiver, from `impl_self_methods` / `trait_box_rows`. A trait that no
//! class, primitive, or box implements has none of those rows, so a value
//! typed as that trait can never be dispatched: codegen would reach an empty
//! dispatch table and ICE. This read-only pass rejects every value-position
//! use (parameter / field / return / local) of such a trait with E0605.
//!
//! Entry/exit: runs after `hir_analyses::trait_dispatch_rows::run` (which fills
//! `program.trait_dispatch_rows`), so the three implementor surfaces are final; it
//! only pushes diagnostics, never mutating the program.

use std::collections::HashSet;

use axle_hir::{HirProgram, HirType, HirTypeDef, TypeId};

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
/// implementor. A non-trait type, or a trait with at least one dispatch row,
/// is left untouched. The `flagged` set keeps the diagnostic to one per
/// offending trait (the first value use carries it).
fn consider(
    program: &HirProgram,
    ty: &HirType,
    span: axle_diagnostics::Span,
    flagged: &mut HashSet<TypeId>,
    errors: &mut Vec<SemanticError>,
) {
    let Some(id) = ty.peel_class_id() else {
        return;
    };
    if !matches!(program.type_def(id), HirTypeDef::Trait { .. }) {
        return;
    }
    if has_implementor(program, id) {
        return;
    }
    if !flagged.insert(id) {
        return;
    }
    let name = trait_name(program, id);
    errors.push(SemanticError::trait_no_implementors(&name, span));
}

/// `true` when at least one class, primitive (`impl Self`), boxed value, or
/// value type (struct / enum) implements `trait_id`. A class carries a
/// `trait_dispatch_rows` row; a primitive an `impl_self_methods` entry; a
/// declared value a `trait_box_rows` entry — a box is minted for every
/// declared `(trait, value)` pair, not only where a coercion site asks, so the
/// pair's row exists whatever the coercion's reachability. The declaration is
/// read too, because it is the only surface that reaches a value type no box
/// can wrap — a template, which has no concrete layout to hold.
fn has_implementor(program: &HirProgram, trait_id: TypeId) -> bool {
    program
        .trait_dispatch_rows
        .keys()
        .any(|(t, _)| *t == trait_id)
        || program
            .impl_self_methods
            .iter()
            .any(|m| m.trait_id == trait_id)
        || program
            .trait_box_rows
            .iter()
            .any(|r| r.trait_id == trait_id)
        || program.types.iter().any(|(id, def)| {
            matches!(def, HirTypeDef::Struct { .. } | HirTypeDef::Enum { .. })
                && program.value_type_trait_closure(*id).contains(&trait_id)
        })
}

/// The declared name of `trait_id`, or a placeholder for the (unreachable)
/// non-trait case so the diagnostic never panics.
fn trait_name(program: &HirProgram, trait_id: TypeId) -> String {
    match program.type_def(trait_id) {
        HirTypeDef::Trait { name, .. } => name.clone(),
        _ => format!("Type{}", trait_id.0),
    }
}
