//! Circuit separation between classes and exceptions — `E0001`.
//!
//! Axle models a throwable as its own kind of type
//! ([`HirTypeDef::Exception`]), not as a class that happens to descend
//! from one. The two circuits differ in the only place it cannot be
//! negotiated: an exception keeps its `__type_id` tag in the *trailing*
//! slot so `message` stays physical field 0 — the layout the native
//! `ExceptionPayload` writes and the throw path reads with a bare load —
//! while a class carries a *leading* tag that shifts every user field by
//! one.
//!
//! A `base` edge that crosses between them therefore produces an object
//! whose fields are addressed one way by its own methods and the other
//! way by its base's, with no diagnostic anywhere. This pass rejects the
//! crossing in both directions:
//!
//! - a `class` whose base chain reaches a throwable — declare it
//!   `exception X { … }` instead;
//! - an `exception` whose base is a plain class — the throwable circuit
//!   is rooted at `Exception`, which derives nothing.
//!
//! It reads the stamped variant
//! ([`HirProgram::class_is_throwable`]), never a name, so it sees a base
//! synthesised from `stdlib_meta.bin` exactly as it sees one declared in
//! the unit being compiled. The AST-level pass
//! (`hir_builder::passes::inheritance_check`) rejects a base *cycle*
//! before lowering; this one owns the circuit question, because only the
//! lowered program knows which circuit a cross-crate base belongs to.

use crate::error::SemanticError;
use axle_common::limits::MAX_INHERITANCE_DEPTH;
use axle_hir::{HirProgram, HirTypeDef, TypeId};

/// Reject every `base` edge that crosses the class / exception circuits.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for (id, def) in &program.types {
        match def {
            HirTypeDef::Class { name, span, .. } => {
                // The whole chain, not just the immediate base: `class A : B`
                // with `class B : Exception` smuggles A into the hierarchy
                // just as directly.
                if chain_reaches_throwable(program, *id) {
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
                        type_name_of(program, *base),
                        *span,
                    ));
                }
            }
            _ => {}
        }
    }
}

/// `true` when any base of `start` (excluding `start` itself) is a
/// throwable. Depth-capped like every other base walk, so a cycle the
/// AST pass has already reported cannot spin here.
fn chain_reaches_throwable(program: &HirProgram, start: TypeId) -> bool {
    program
        .base_chain(start)
        .skip(1)
        .take(MAX_INHERITANCE_DEPTH)
        .any(|id| program.class_is_throwable(id))
}

/// Display name of `id` for the diagnostic, or a placeholder when the id
/// resolves to no named type — the message is about the crossing, and a
/// missing name must not cost the diagnostic.
fn type_name_of(program: &HirProgram, id: TypeId) -> &str {
    match program.type_def(id) {
        HirTypeDef::Class { name, .. }
        | HirTypeDef::Exception { name, .. }
        | HirTypeDef::Struct { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Trait { name, .. } => name,
        _ => "its base",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;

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
            checked: false,
            span: Span::dummy(),
        }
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
}
