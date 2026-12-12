//! `T | null` over a value type or an inline aggregate — `E0001` when `T` owns a resource.
//!
//! A `T | null` is the null pointer when `T` is pointer-shaped
//! (`axle_hir_core::ty::nullable::is_tagged`: a class, exception, `string` or heap
//! wrapper).
//!
//! Anything else, the value primitives and the value types, has no bit
//! pattern to spare and lowers to the tagged `{ i1 present, T value }` form.
//!
//! The tagged form carries no teardown. For a payload owning nothing that is
//! the whole story (`Event | null` works).
//!
//! For a payload holding a `string`, an object, a `Shared` / `Weak` handle or
//! an array, the release would have to be *conditioned on the present flag*,
//! which no drop path emits: the resource would never be released. This check
//! refuses the type rather than leak.
//!
//! # Why a check, not a rule in type resolution
//!
//! "Does this type own a resource" reads a *definition*, and during lowering a type
//! declared further down is an empty placeholder that would answer "owns nothing".
//! Here the program is whole.

use std::iter;

use axle_diagnostics::Span;
use axle_hir_core::ty::{ArraySize, HirType};

use axle_hir::pretty;
use axle_hir::program::{HirProgram, HirTypeDef};

use crate::error::SemanticError;
use crate::hir_checks::harness;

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
fn fields_of(def: &HirTypeDef) -> &[axle_hir::program::HirField] {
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
        HirType::Bounded { .. }
        | HirType::I8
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

#[cfg(test)]
mod tests {
    use crate::error::{ErrorCode, SemanticError};
    use crate::tests::analyze_code_recovering;

    /// Every diagnostic `source` draws. The fixture must lex and parse, so an
    /// accepted program is never an empty list born of a broken fixture.
    fn refusals(source: &str) -> Vec<SemanticError> {
        analyze_code_recovering(source).1
    }

    fn count(errors: &[SemanticError], code: ErrorCode) -> usize {
        errors.iter().filter(|e| e.code == code).count()
    }

    /// `Slot` owns a `string`, so `Slot | null` has no teardown the flag can guard.
    const OWNING_SLOT: &str = r#"struct Slot { pub name : string; pub index : i32; }
"#;

    #[test]
    fn test_nullable_repr_owning_struct_parameter_refused_once() {
        let source = format!(
            "{OWNING_SLOT}fn take(s : Slot | null) : i32 {{ return 0; }}\nfn main() : i32 {{ return 0; }}\n"
        );
        let errors = refusals(&source);
        assert_eq!(count(&errors, ErrorCode::E0001), 1, "{errors:?}");
    }

    #[test]
    fn test_nullable_repr_owning_struct_local_refused_once() {
        let source = format!(
            "{OWNING_SLOT}fn main() : i32 {{\n    let s : Slot | null = null;\n    return 0;\n}}\n"
        );
        let errors = refusals(&source);
        assert_eq!(count(&errors, ErrorCode::E0001), 1, "{errors:?}");
    }

    #[test]
    fn test_nullable_repr_owning_struct_return_type_refused_once() {
        let source = format!(
            "{OWNING_SLOT}fn find() : Slot | null {{\n    return null;\n}}\nfn main() : i32 {{ return 0; }}\n"
        );
        let errors = refusals(&source);
        assert_eq!(count(&errors, ErrorCode::E0001), 1, "{errors:?}");
    }

    /// A composite is walked, so a nullable hidden in a tuple is refused as a
    /// bare one would be.
    #[test]
    fn test_nullable_repr_owning_struct_inside_tuple_refused_once() {
        let source = format!(
            "{OWNING_SLOT}fn take(t : (Slot | null, i32)) : i32 {{ return 0; }}\nfn main() : i32 {{ return 0; }}\n"
        );
        let errors = refusals(&source);
        assert_eq!(count(&errors, ErrorCode::E0001), 1, "{errors:?}");
    }

    /// A field is a declared storage location: the struct that holds it is
    /// checked even when no function ever mentions it.
    #[test]
    fn test_nullable_repr_owning_struct_field_refused_once() {
        let source = format!(
            "{OWNING_SLOT}struct Holder {{ pub slot : Slot | null; }}\nfn main() : i32 {{ return 0; }}\n"
        );
        let errors = refusals(&source);
        assert_eq!(count(&errors, ErrorCode::E0001), 1, "{errors:?}");
    }

    /// A payload owning nothing has no release to condition, so `T | null`
    /// over it lowers to the tagged pair and is accepted.
    #[test]
    fn test_nullable_repr_inert_struct_parameter_is_accepted() {
        let source = r#"struct Pt { pub x : i32; pub y : i32; }
fn take(p : Pt | null) : i32 { return 0; }
fn main() : i32 { return 0; }
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0001), 0, "{errors:?}");
    }

    /// A class nullable is the null pointer itself, so the payload's ownership
    /// does not change the representation.
    #[test]
    fn test_nullable_repr_nullable_class_is_accepted() {
        let source = r#"class Cell {
    pub(file) n : i32;
    constructor(v : i32) { self.n = v; }
}
fn take(c : Cell | null) : i32 { return 0; }
fn main() : i32 { return 0; }
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0001), 0, "{errors:?}");
    }
}
