//! `extern "C"` records — the two ways a promised layout could be made
//! and then quietly broken.
//!
//! Pipeline role: a blocking check over the final type table. Entry: a
//! `HirProgram` whose types are registered and whose `layout_repr` names
//! the records that declared a layout. Exit: E0749 for a field the other
//! side has no declaration for, E0750 for a class whose promise a
//! *different* declaration breaks. Rewrites nothing.
//!
//! Why a whole-program check and not a rule at the declaration: both
//! questions need the finished type table. A field's type may name a
//! record declared further down the file, and "is this class inherited
//! from" is answered by every *other* class in the program — neither is
//! visible while the declaration itself is being lowered.
//!
//! What is deliberately **not** checked here: that the record is
//! non-empty, or that its fields are ones C would find useful. An empty
//! `extern "C" struct` is a legal C struct and a legal Axle one; the
//! marker promises an arrangement, not a purpose.

use axle_hir::{ArraySize, HirProgram, HirType, HirTypeDef, TypeId};

use crate::error::SemanticError;
use crate::pretty;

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
/// The same set a record's fields must satisfy, plus `void` for a return,
/// and for the same reason: what crosses is bytes, and an Axle-managed
/// value is bytes only the Axle runtime can interpret. An `extern "C" fn`
/// *importing* a symbol is not checked here — its signature describes
/// something already written on the other side, and a mismatch there is
/// the author's claim about foreign code rather than a shape this compiler
/// is producing.
fn check_export_signature(
    program: &HirProgram,
    f: &axle_hir::HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    // A record *by value* is representable (it has a C declaration and an
    // `extern "C"` layout) but not passable: Axle hands it through a pointer to
    // the caller's storage while the C ABI classifies its fields into registers,
    // so the callee reads the wrong bytes and reports nothing. Hence its own
    // message — the fix is a `ptr<T>` parameter, not a different type.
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
    // `void` is a return C has, and the one shape the field rule has no
    // reason to admit.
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
/// The marker promises offsets the other side computes and reads at. An
/// offset can be honoured for any field — the arithmetic does not care —
/// so the refusal is not about *where* the field sits but about what is
/// found there: a `string` is the runtime's `{ ptr, len }` pair, a class
/// field is a pointer into a refcounted allocation, and handing either to
/// C produces a program that reads the right address and the wrong thing.
fn check_fields_are_c_representable(
    program: &HirProgram,
    def: &HirTypeDef,
    errors: &mut Vec<SemanticError>,
) {
    let (fields, span) = match def {
        HirTypeDef::Struct { fields, span, .. } | HirTypeDef::Class { fields, span, .. } => {
            (fields, *span)
        }
        _ => return,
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
/// A class with a subclass earns the leading `__type_id` word so a
/// polymorphic receiver can read its tag, and that word shifts every field
/// after it. The declaration that breaks the promise is the *subclass's*,
/// written somewhere else entirely — which is exactly why this cannot be
/// a rule at the marked declaration, and why the diagnostic names both.
fn check_class_is_not_inherited(
    program: &HirProgram,
    id: TypeId,
    def: &HirTypeDef,
    errors: &mut Vec<SemanticError>,
) {
    let (name, span) = match def {
        HirTypeDef::Class { name, span, .. } => (name, *span),
        _ => return,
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
/// The accepted set is closed and small on purpose: the scalars, a raw
/// pointer, a fixed-size array of an accepted element, and another record
/// that made the same promise. Everything else is refused — including
/// anything the compiler might later teach C to read, because widening
/// this set is a decision and inheriting it by a wildcard is not.
///
/// `depth` bounds the recursion through nested records. A record cannot
/// contain itself by value, so a well-formed program terminates long
/// before the bound; the bound is what stops a malformed one from
/// recursing instead of diagnosing.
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
        // A raw pointer is an address, which is the one Axle type whose
        // meaning is identical on both sides.
        HirType::Ptr(_) => true,
        // A thin C function pointer is an address the other side both
        // produces and consumes — a callback field in a struct, a callback
        // parameter — and is exactly one machine word. The *fat* Axle
        // function value is not, and falls through to the refusal.
        HirType::Function(sig) if sig.abi.is_thin() => true,
        // A statically-sized array is `T[N]` laid out inline, exactly what
        // C's `T[N]` is. A dynamic one is a runtime-managed allocation.
        HirType::Array { elem, size } => {
            !matches!(size, ArraySize::Dynamic) && is_c_representable(program, elem, depth + 1)
        }
        // Another record, and only if it made the same promise: a nested
        // ordinary struct would be packed by a heuristic, so the outer
        // record's offsets would be right and the inner ones would not.
        HirType::User(id) => {
            program.layout_repr.contains_key(id)
                && matches!(
                    program.types.iter().find(|(t, _)| t == id).map(|(_, d)| d),
                    Some(HirTypeDef::Struct { .. }) | Some(HirTypeDef::Class { .. })
                )
        }
        // Every other shape is refused by name, so a new type is a decision
        // here rather than an inherited refusal.
        HirType::Function(_)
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
