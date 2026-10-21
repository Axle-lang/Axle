//! `T | null` over a value type — `E0001` when `T` owns a resource.
//!
//! A `T | null` has two representations, and which one a `T` gets is
//! decided by whether it is pointer-shaped (`axle_hir::nullable::is_tagged`).
//! A class, an exception, a `string` or a heap wrapper is a pointer, so
//! `null` is the null pointer. Everything else — the value primitives, and
//! the value types (`struct` / `enum`) — is laid out inline with no bit
//! pattern to spare, so it lowers to the tagged `{ i1 present, T value }`
//! form.
//!
//! The tagged form carries no teardown. For a payload that owns nothing
//! that is the whole story, and `Event | null` works. For a payload
//! holding a `string`, an object, a `Shared` / `Weak` handle or an array,
//! releasing it would have to be *conditioned on the present flag*, and
//! no drop path emits that shape: the resource would simply never be
//! released. This check refuses the type rather than leaking, and names
//! the property of the type that is the problem.
//!
//! # Why a check and not a rule in type resolution
//!
//! "Does this type own a resource" is a question about a *definition*,
//! and during lowering a type declared further down the file is still an
//! empty placeholder — it would answer "owns nothing" and let the leak
//! through, purely because of where the author put the declaration. Here
//! the program is whole.

use std::iter;

use axle_diagnostics::Span;
use axle_hir::{HirProgram, HirType, HirTypeDef};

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
/// A `Trait` declares no storage, an `Alias` names another type, and an
/// `Enum`'s payloads are `super::enum_payload`'s business — it decides
/// which payload shapes the tag-keyed teardown can release, and a
/// nullable that reaches this check through a variant was already refused
/// there.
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
/// Composites are walked rather than only tested at the top, because a
/// `Slot? []` or a `(Slot?, i32)` reaches codegen with the same
/// representation-less payload as a bare `Slot?` — the slot it sits in
/// changes nothing about the value.
fn report_unrepresentable(
    program: &HirProgram,
    ty: &HirType,
    span: Span,
    errors: &mut Vec<SemanticError>,
) {
    if let HirType::Nullable(inner) = ty {
        if let HirType::User(id) = inner.as_ref() {
            if program.is_value_type(*id) && !program.is_inert_value_type(*id) {
                let pretty = pretty::pretty_type(&program.types, inner);
                errors.push(SemanticError::nullable_owning_value_type(&pretty, span));
            }
        }
    }
    for child in type_children(ty) {
        report_unrepresentable(program, child, span, errors);
    }
}

/// The types `ty` is built out of — what a nullable can hide behind.
///
/// A `User(id)` is deliberately *not* expanded: its fields are visited
/// once, at the declaration, so a type used in twenty signatures reports
/// its bad field once instead of twenty times.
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
        // A trait application's arguments describe the contract, not the
        // storage: the value is the object pointer whatever they name, so a
        // nullable inside one is not the shape this check refuses.
        HirType::TraitObject { .. } => Vec::new(),
    }
}
