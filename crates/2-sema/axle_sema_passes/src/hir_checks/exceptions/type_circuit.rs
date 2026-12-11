//! Circuit separation between classes and exceptions — `E0001`.
//!
//! A throwable is its own kind of type ([`HirTypeDef::Exception`]), not a class
//! descending from one. An exception keeps its `__type_id` tag in the *trailing*
//! slot so `message` stays physical field 0 (the layout the native
//! `ExceptionPayload` writes and the throw path loads bare), while a class carries
//! a *leading* tag shifting every user field by one.
//!
//! A `base` edge crossing the two yields an object whose fields its own methods
//! and its base's address differently, silently. Rejected both ways:
//!
//! - a `class` whose base chain reaches a throwable (declare an `exception`);
//! - an `exception` whose base is a plain class (the circuit is rooted at
//!   `Exception`).
//!
//! The same contract has a third face: a throwable's field 0 is read and released
//! as the `message` string, so an `exception` whose first field is anything else is
//! rejected.
//!
//! It reads the stamped variant ([`HirProgram::class_is_throwable`]), never a name,
//! so a stdlib-synthesised base is seen like a declared one.
//!
//! `hir_builder::pre_passes::inheritance_check` rejects a base *cycle* earlier; this
//! owns the circuit question, since only the lowered program knows which circuit
//! a cross-crate base belongs to.

use axle_common::abi::EXCEPTION_MESSAGE_FIELD_INDEX;

use axle_hir::pretty;
use axle_hir::program::{HirProgram, HirTypeDef};

use crate::error::SemanticError;

/// Reject every `base` edge that crosses the class / exception circuits, and
/// every exception whose physical field 0 is not a `string`.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for (id, def) in &program.types {
        check_message_slot(program, def, errors);
        match def {
            HirTypeDef::Class { name, span, .. } => {
                // The whole chain: `class A : B` with `class B : Exception` crosses too.
                if program.base_chain_reaches_throwable(*id) {
                    errors.push(SemanticError::class_extends_exception_forbidden(
                        name, *span,
                    ));
                }
            }
            HirTypeDef::Exception {
                name,
                base: Some(base),
                span,
                ..
            } => {
                if !program.class_is_throwable(*base) {
                    errors.push(SemanticError::exception_extends_class_forbidden(
                        name,
                        program.type_def(*base).name(),
                        *span,
                    ));
                }
            }
            HirTypeDef::Exception { base: None, .. }
            | HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => {}
        }
    }
}

/// Reject an exception whose field at [`EXCEPTION_MESSAGE_FIELD_INDEX`] is not
/// a `string`. A field-less throwable has no slot to misread and passes.
fn check_message_slot(program: &HirProgram, def: &HirTypeDef, errors: &mut Vec<SemanticError>) {
    let HirTypeDef::Exception {
        name, fields, span, ..
    } = def
    else {
        return;
    };
    let Some(slot) = fields.get(EXCEPTION_MESSAGE_FIELD_INDEX as usize) else {
        return;
    };
    if !slot.ty.is_string() {
        let found = pretty::pretty_type(&program.types, &slot.ty);
        errors.push(SemanticError::exception_message_slot(name, &found, *span));
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::TypeId;
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::HirType;

    use axle_hir::program::HirField;

    use super::*;

    fn class(name: &str, base: Option<TypeId>) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        }
    }

    fn exception(name: &str, base: Option<TypeId>) -> HirTypeDef {
        HirTypeDef::Exception {
            name: name.into(),
            base,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            span: Span::dummy(),
        }
    }

    /// An exception declaring `fields` in that physical order, over `Exception`.
    fn exception_with_fields(name: &str, fields: Vec<(&str, HirType)>) -> HirTypeDef {
        let fields = fields
            .into_iter()
            .map(|(field, ty)| HirField {
                name: field.into(),
                ty,
                span: Span::dummy(),
                visibility: Visibility::Public,
            })
            .collect();
        HirTypeDef::Exception {
            name: name.into(),
            base: None,
            traits: Vec::new(),
            fields,
            methods: Vec::new(),
            span: Span::dummy(),
        }
    }

    #[test]
    fn test_type_circuit_exception_with_a_non_string_first_field_is_rejected() {
        let mut p = HirProgram::default();
        p.push_type(exception_with_fields(
            "Coded",
            vec![("code", HirType::I32), ("message", HirType::String)],
        ));

        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(
            errors.len(),
            1,
            "the integer sits where the message is read"
        );
    }

    #[test]
    fn test_type_circuit_exception_with_the_message_first_is_accepted() {
        let mut p = HirProgram::default();
        p.push_type(exception_with_fields(
            "Coded",
            vec![("message", HirType::String), ("code", HirType::I32)],
        ));
        p.push_type(exception_with_fields("Bare", Vec::new()));

        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.is_empty(), "{}", errors.len());
    }

    #[test]
    fn test_type_circuit_class_extending_exception_is_rejected() {
        let mut p = HirProgram::default();
        let root = p.push_type(exception("Exception", None));
        p.push_type(class("Smuggler", Some(root)));

        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(errors.len(), 1, "the crossing is reported exactly once");
    }

    #[test]
    fn test_type_circuit_class_extending_exception_transitively_is_rejected() {
        // The chain, not the immediate base: `Smuggler : Middle : Exception`
        // is the same smuggling one hop further out, and it is the shape a
        // stdlib-synthesised middle type takes.
        let mut p = HirProgram::default();
        let root = p.push_type(exception("Exception", None));
        let middle = p.push_type(exception("IOException", Some(root)));
        p.push_type(class("Smuggler", Some(middle)));

        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn test_type_circuit_exception_extending_class_is_rejected() {
        let mut p = HirProgram::default();
        let obj = p.push_type(class("Object", None));
        p.push_type(exception("Rogue", Some(obj)));

        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(errors.len(), 1, "the crossing is symmetric");
    }

    #[test]
    fn test_type_circuit_same_circuit_chains_are_accepted() {
        let mut p = HirProgram::default();
        let root = p.push_type(exception("Exception", None));
        p.push_type(exception("IOException", Some(root)));
        let base = p.push_type(class("Shape", None));
        p.push_type(class("Circle", Some(base)));

        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.is_empty(),
            "neither chain crosses: {:?}",
            errors.len()
        );
    }

    /// The first slot is read as the message whatever type it carries, so a
    /// `bool` there is refused exactly as an integer is.
    #[test]
    fn test_type_circuit_exception_with_a_bool_first_field_is_rejected() {
        let mut p = HirProgram::default();
        p.push_type(exception_with_fields(
            "Flagged",
            vec![("flag", HirType::Bool), ("message", HirType::String)],
        ));

        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(errors.len(), 1, "{errors:?}");
    }

    /// The diagnostic names the class that crossed, so the user sees which class
    /// to declare as an `exception` instead.
    #[test]
    fn test_type_circuit_class_crossing_names_the_class() {
        let mut p = HirProgram::default();
        let root = p.push_type(exception("Exception", None));
        p.push_type(class("Smuggler", Some(root)));

        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].message.contains("`class Smuggler`"),
            "{}",
            errors[0].message
        );
    }
}
