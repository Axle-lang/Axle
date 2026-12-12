//! `extern "C"` records — the two ways a promised layout could be made
//! and then quietly broken.
//!
//! A blocking check over the final type table. Entry: a `HirProgram` whose types
//! are registered and whose `layout_repr` names the records that declared a
//! layout. Exit: E0749 for a field the other side has no declaration for, E0750
//! for a class whose promise a *different* declaration breaks. Rewrites nothing.
//!
//! Whole-program because both questions need the finished type table: a field may
//! name a record declared further down, and "is this class inherited from" is
//! answered by every *other* class.
//!
//! Not checked: that the record is non-empty or useful. The marker promises an
//! arrangement, not a purpose.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{ArraySize, HirType};

use axle_hir::pretty;
use axle_hir::program::{HirProgram, HirTypeDef};

use crate::error::SemanticError;

/// Run every refusal that keeps a C-side promise keepable.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for (id, def) in &program.types {
        if !program.layout_repr.contains_key(id) {
            continue;
        }
        check_fields_are_c_representable(program, def, errors);
        check_class_is_not_inherited(program, *id, def, errors);
    }
    for f in &program.functions {
        if f.c_export {
            check_export_signature(program, f, errors);
        }
    }
}

/// An exported symbol's parameters and return must be shapes the other
/// side can build and read.
///
/// The set a record's fields must satisfy, plus `void` for a return: an
/// Axle-managed value is bytes only the Axle runtime can interpret. An imported
/// `extern "C" fn` is not checked: its signature is the author's claim about
/// foreign code.
fn check_export_signature(
    program: &HirProgram,
    f: &axle_hir::program::HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    // A record by value is representable but not passable: Axle passes a pointer
    // while the C ABI classifies its fields into registers, so the callee reads
    // wrong bytes silently. Its own message: the fix is a `ptr<T>`.
    let render = |ty: &HirType| pretty::pretty_type(&program.types, ty);
    for p in &f.params {
        if matches!(p.ty, HirType::User(_)) {
            errors.push(SemanticError::export_passes_record_by_value(
                &f.name,
                "parameters",
                &render(&p.ty),
                f.span,
            ));
        } else if !is_c_representable(program, &p.ty, 0) {
            errors.push(SemanticError::export_signature_not_c_representable(
                &f.name,
                "parameters",
                &render(&p.ty),
                f.span,
            ));
        }
    }
    // `void` is a return C has, and no field.
    if matches!(f.return_type, HirType::User(_)) {
        errors.push(SemanticError::export_passes_record_by_value(
            &f.name,
            "return type",
            &render(&f.return_type),
            f.span,
        ));
    } else if !matches!(f.return_type, HirType::Unit)
        && !is_c_representable(program, &f.return_type, 0)
    {
        errors.push(SemanticError::export_signature_not_c_representable(
            &f.name,
            "return type",
            &render(&f.return_type),
            f.span,
        ));
    }
}

/// Every field of the record must be a shape C has a declaration for.
///
/// The refusal is about what is found at an offset, not where: a `string` is the
/// runtime's `{ ptr, len }` pair and a class field a pointer into a refcounted
/// allocation, so C would read the right address and the wrong thing.
fn check_fields_are_c_representable(
    program: &HirProgram,
    def: &HirTypeDef,
    errors: &mut Vec<SemanticError>,
) {
    let (fields, span) = match def {
        HirTypeDef::Struct { fields, span, .. } | HirTypeDef::Class { fields, span, .. } => {
            (fields, *span)
        }
        HirTypeDef::Exception { .. }
        | HirTypeDef::Trait { .. }
        | HirTypeDef::Enum { .. }
        | HirTypeDef::Alias { .. } => return,
    };
    for f in fields {
        if !is_c_representable(program, &f.ty, 0) {
            let rendered = pretty::pretty_type(&program.types, &f.ty);
            errors.push(SemanticError::extern_field_not_c_representable(
                &f.name, &rendered, span,
            ));
        }
    }
}

/// An `extern "C" class` that something extends breaks its own promise.
///
/// A class with a subclass earns the leading `__type_id` word, shifting every
/// field. The breaking declaration is the *subclass's*, elsewhere, so this cannot
/// be a rule at the marked declaration and the diagnostic names both.
fn check_class_is_not_inherited(
    program: &HirProgram,
    id: TypeId,
    def: &HirTypeDef,
    errors: &mut Vec<SemanticError>,
) {
    let (name, span) = match def {
        HirTypeDef::Class { name, span, .. } => (name, *span),
        HirTypeDef::Struct { .. }
        | HirTypeDef::Exception { .. }
        | HirTypeDef::Trait { .. }
        | HirTypeDef::Enum { .. }
        | HirTypeDef::Alias { .. } => return,
    };
    let Some((_, sub_name)) = program
        .types
        .iter()
        .find_map(|(other, other_def)| match other_def {
            HirTypeDef::Class {
                name: sub,
                base: Some(base),
                ..
            } if *base == id && *other != id => Some((*other, sub.clone())),
            _ => None,
        })
    else {
        return;
    };
    errors.push(SemanticError::extern_class_is_inherited(
        name, &sub_name, span,
    ));
}

/// Whether `ty` is a shape the other side of the boundary has a
/// declaration for.
///
/// The accepted set is closed on purpose: the scalars, a raw pointer, a
/// fixed-size array of an accepted element, and another record that made the same
/// promise. Widening it is a decision, not something to inherit by a wildcard.
///
/// `depth` stops a malformed self-containing record from recursing instead of
/// diagnosing.
fn is_c_representable(program: &HirProgram, ty: &HirType, depth: u8) -> bool {
    const MAX_NESTING: u8 = 16;
    if depth >= MAX_NESTING {
        return false;
    }
    match ty {
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char => true,
        // An address means the same on both sides.
        HirType::Ptr(_) => true,
        // A thin C function pointer is one machine word both sides produce and consume;
        // the *fat* Axle function value falls through to the refusal.
        HirType::Function(sig) if sig.abi.is_thin() => true,
        // Inline `T[N]` is C's `T[N]`; a dynamic array is a runtime allocation.
        HirType::Array { elem, size } => {
            !matches!(size, ArraySize::Dynamic) && is_c_representable(program, elem, depth + 1)
        }
        // Only if it made the same promise: an ordinary struct is packed by a heuristic.
        HirType::User(id) => {
            program.layout_repr.contains_key(id)
                && matches!(
                    program.types.iter().find(|(t, _)| t == id).map(|(_, d)| d),
                    Some(HirTypeDef::Struct { .. }) | Some(HirTypeDef::Class { .. })
                )
        }
        // Refused by name, so a new type is a decision here. A window is a
        // promise only an Axle store keeps: the other side can write any value
        // of the base into the field, and the analyses would trust it.
        HirType::Bounded { .. }
        | HirType::Function(_)
        | HirType::String
        | HirType::Unit
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::ArenaRef(..)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Future(_)
        | HirType::Vec { .. }
        | HirType::Tuple(_)
        | HirType::TraitObject { .. }
        | HirType::TypeParam(_)
        | HirType::Error => false,
    }
}
