//! `T | null` over a value type or an inline aggregate — `E0001` when `T` owns a resource.
//!
//! A `T | null` is the null pointer when `T` is pointer-shaped
//! (`axle_hir::nullable::is_tagged`: a class, exception, `string` or heap
//! wrapper). Anything else, the value primitives and the value types, has no bit
//! pattern to spare and lowers to the tagged `{ i1 present, T value }` form.
//!
//! The tagged form carries no teardown. For a payload owning nothing that is the
//! whole story (`Event | null` works). For a payload holding a `string`, an
//! object, a `Shared` / `Weak` handle or an array, the release would have to be
//! *conditioned on the present flag*, which no drop path emits: the resource would
//! never be released. This check refuses the type rather than leak.
//!
//! # Why a check, not a rule in type resolution
//!
//! "Does this type own a resource" reads a *definition*, and during lowering a type
//! declared further down is an empty placeholder that would answer "owns nothing".
//! Here the program is whole.

use std::iter;

use axle_diagnostics::Span;
use axle_hir::{ArraySize, HirProgram, HirType, HirTypeDef};

use crate::error::SemanticError;
use crate::hir_checks::harness;
use crate::pretty;

/// Reject every `T | null` whose `T` is a resource-owning value type.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for (_, def) in &program.types {
        for field in fields_of(def) {
            report_unrepresentable(program, &field.ty, field.span, errors);
        }
    }
    harness::for_each_user_function(program, errors, |f, errors| {
        for p in &f.params {
            report_unrepresentable(program, &p.ty, p.span, errors);
        }
        for l in &f.locals {
            report_unrepresentable(program, &l.ty, l.span, errors);
        }
        report_unrepresentable(program, &f.return_type, f.span, errors);
    });
}

/// The declared fields of a type that has any.
///
/// A `Trait` declares no storage, an `Alias` names another type, and an `Enum`'s
/// payloads are `super::enum_payload`'s, which already refused a nullable reached
/// through a variant.
fn fields_of(def: &HirTypeDef) -> &[axle_hir::HirField] {
    match def {
        HirTypeDef::Struct { fields, .. }
        | HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. } => fields,
        HirTypeDef::Trait { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => &[],
    }
}

/// Emit `E0001` for every nullable **inside** `ty` whose payload is a
/// resource-owning value type.
///
/// Composites are walked, not only tested at the top: a `Slot? []` or
/// `(Slot?, i32)` reaches codegen with the same payload as a bare `Slot?`.
fn report_unrepresentable(
    program: &HirProgram,
    ty: &HirType,
    span: Span,
    errors: &mut Vec<SemanticError>,
) {
    if let HirType::Nullable(inner) = ty {
        if owns_a_resource(program, inner) {
            let pretty = pretty::pretty_type(&program.types, inner);
            errors.push(SemanticError::nullable_owning_value_type(&pretty, span));
        }
    }
    for child in type_children(ty) {
        report_unrepresentable(program, child, span, errors);
    }
}

/// Whether `ty`, a nullable's payload, is laid out inline and holds a resource its
/// teardown would have to release: a value type with an owning field, or a tuple
/// or a static array with an owning element. A pointer-shaped payload is not
/// asked: its null is the null pointer, and its release already skips it.
fn owns_a_resource(program: &HirProgram, ty: &HirType) -> bool {
    match ty {
        HirType::User(id) => program.is_value_type(*id) && !program.is_inert_value_type(*id),
        HirType::Tuple(items) => items.iter().any(|t| holds_a_resource(program, t)),
        HirType::Array {
            elem,
            size: ArraySize::Static(_),
        } => holds_a_resource(program, elem),
        _ => false,
    }
}

/// Whether a value of `ty`, as an element of an inline aggregate, is or contains a
/// resource.
fn holds_a_resource(program: &HirProgram, ty: &HirType) -> bool {
    ty.names_heap_storage() || owns_a_resource(program, ty)
}

/// The types `ty` is built out of — what a nullable can hide behind.
///
/// A `User(id)` is not expanded: its fields are visited once, at the declaration,
/// so a bad field is reported once however many signatures use the type.
fn type_children(ty: &HirType) -> Vec<&HirType> {
    match ty {
        HirType::Nullable(inner)
        | HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::HeapWeak(inner)
        | HirType::Borrow(inner)
        | HirType::ArenaRef(inner, _)
        | HirType::Array { elem: inner, .. }
        | HirType::Range(inner)
        | HirType::Future(inner) => vec![inner],
        HirType::Tuple(items) => items.iter().collect(),
        HirType::Ptr(inner) => inner.iter().map(|b| b.as_ref()).collect(),
        HirType::Function(sig) => sig
            .params
            .iter()
            .chain(iter::once(sig.return_type.as_ref()))
            .collect(),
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
        | HirType::Char
        | HirType::String
        | HirType::Unit
        | HirType::User(_)
        | HirType::Vec { .. }
        | HirType::TypeParam(_)
        | HirType::Error => Vec::new(),
        // Trait arguments describe the contract, not storage: the value is the object pointer.
        HirType::TraitObject { .. } => Vec::new(),
    }
}
