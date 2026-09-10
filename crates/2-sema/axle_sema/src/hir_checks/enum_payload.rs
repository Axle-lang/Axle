//! Enum payload shapes — `E0001`.
//!
//! A variant payload has to be something the tag-keyed teardown
//! (`DropEnumPayload`) knows how to release at scope exit. Which shapes
//! those are is [`HirProgram::is_supported_enum_payload`]; this file is
//! the walk that asks it once per declared variant field, and the
//! diagnostic that names what was refused.
//!
//! # Why a check and not a rule in the lowering
//!
//! The admissible set includes an `enum` that carries no payload of its
//! own — such a value *is* a scalar, its representation is its tag — and
//! that is a question about **another type's definition**. During
//! `type_def::enum_` a type declared further down the file is still an
//! empty placeholder, so asking there would answer "not an enum" for a
//! payload written above its declaration and "an enum" for the same
//! payload written below it. A type-level rule that depends on where the
//! author put the declaration is not a rule. Here the program is whole.

use axle_hir::{HirProgram, HirTypeDef};

use crate::error::SemanticError;
use crate::pretty;

/// Reject every variant payload the enum lowering has no teardown for.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for (_, def) in &program.types {
        let HirTypeDef::Enum { name, variants, .. } = def else {
            continue;
        };
        for variant in variants {
            for ty in &variant.fields {
                if !program.is_supported_enum_payload(ty) {
                    let pretty = pretty::pretty_type(&program.types, ty);
                    errors.push(SemanticError::enum_payload_unsupported(
                        name,
                        &variant.name,
                        &pretty,
                        variant.span,
                    ));
                }
            }
        }
    }
}
