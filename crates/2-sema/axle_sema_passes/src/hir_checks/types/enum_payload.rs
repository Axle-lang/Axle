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
//! that is a question about **another type's definition**.
//!
//! During `type_def::enum_` a type declared further down the file is still an
//! empty placeholder, so asking there would answer "not an enum" for a payload
//! written above its declaration and "an enum" for the same payload written
//! below it. A type-level rule that depends on where the author put the
//! declaration is not a rule. Here the program is whole.

use axle_hir::pretty;
use axle_hir::program::{HirProgram, HirTypeDef};

use crate::error::SemanticError;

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

    /// A struct payload is refused even when every field is a scalar: only a
    /// tag-only enum is admitted as a `User` payload, and a struct is not one.
    #[test]
    fn test_enum_payload_inert_struct_refused_at_the_variant() {
        let source = r#"struct Pt { pub x : i32; }
enum E { Wrap(Pt), Empty }
fn main() : i32 { return 0; }
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0001), 1, "{errors:?}");
        assert!(
            errors[0].message.contains("E::Wrap"),
            "the message names the variant: {}",
            errors[0].message
        );
    }

    #[test]
    fn test_enum_payload_string_is_accepted() {
        let source = r#"enum E { Boxed(string), Empty }
fn main() : i32 { return 0; }
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0001), 0, "{errors:?}");
    }

    /// A payload-free enum is its tag, so a variant may carry one.
    #[test]
    fn test_enum_payload_tag_only_enum_is_accepted() {
        let source = r#"enum Inner { Empty, Full }
enum Outer { Wrapped(Inner), Bare }
fn main() : i32 { return 0; }
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0001), 0, "{errors:?}");
    }

    /// Each refused payload is its own diagnostic, naming its own variant.
    #[test]
    fn test_enum_payload_two_refused_variants_report_two_diagnostics() {
        let source = r#"struct Pt { pub x : i32; }
enum E { A(Pt), B(Pt) }
fn main() : i32 { return 0; }
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0001), 2, "{errors:?}");
        assert!(
            errors.iter().any(|e| e.message.contains("E::A")),
            "{errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.message.contains("E::B")),
            "{errors:?}"
        );
    }

    #[test]
    fn test_enum_payload_i64_is_accepted() {
        let source = r#"enum E { N(i64), Z }
fn main() : i32 { return 0; }
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0001), 0, "{errors:?}");
    }
}
