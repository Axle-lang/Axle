//! `@derive(...)` desugaring.
//!
//! A `@derive(Trait)` annotation on a class is expanded — right after the
//! class is parsed, while its annotations are in hand — into synthesised
//! method members plus a `: <Trait>` conformance, so the generated
//! code flows through the normal lowering, conformance, and codegen paths
//! unchanged (a purely syntactic expansion, like a macro). Each synthesiser
//! injects its method(s) and posts the matching capability trait
//! (`Eq` / `Ord` / `Hashable` / `ToString` / `Clone`, declared in
//! `runtime/lang`), so a derived class is a real trait implementer rather
//! than only a structural match.
//!
//! ## Adding a derivable trait
//!
//! One file per trait holds its synthesiser; [`build`] holds the shared node
//! constructors. To make a new trait derivable: add `derive/<trait>.rs` with
//! a `derive_<trait>` method, then add one [`Derivable`] row to [`DERIVABLES`]
//! below. The scan, the dispatch, and the `parse_declaration` call site never
//! change — derivation is data-driven over that table.

mod build;
mod clone;
mod eq;
mod hashable;
mod ord;
mod tostring;
mod value;

use axle_ast::declaration::ClassDecl;
use axle_ast::declaration::{Annotation, AnnotationArg, DeclarationKind, DERIVE};
use axle_ast::expression::ExpressionKind;
use axle_ast::Span;

use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

/// One derivable trait: the `@derive` name and the synthesiser that injects
/// its method(s) into the class. The registry the dispatch iterates. The
/// `Span` is the class declaration's start, threaded so every synthesised
/// node — and any derive diagnostic — is attributed to the class rather
/// than the (already-consumed) token following it.
struct Derivable {
    name: &'static str,
    synthesise: fn(&mut Parser, &mut ClassDecl, Span) -> Result<(), ParseError>,
}

/// Every derivable trait. Extending derivation = one row here + its file.
const DERIVABLES: &[Derivable] = &[
    Derivable {
        name: eq::TRAIT,
        synthesise: Parser::derive_eq,
    },
    Derivable {
        name: "Ord",
        synthesise: Parser::derive_ord,
    },
    Derivable {
        name: hashable::TRAIT,
        synthesise: Parser::derive_hashable,
    },
    Derivable {
        name: "ToString",
        synthesise: Parser::derive_tostring,
    },
    Derivable {
        name: "Clone",
        synthesise: Parser::derive_clone,
    },
];

impl Parser {
    /// Expand every `@derive(...)` on a freshly-parsed declaration. A no-op
    /// for anything but a class, a struct or an enum, and for one with no derive
    /// annotation — except on an exception, where the annotation is refused.
    pub(crate) fn expand_derives(
        &mut self,
        kind: &mut DeclarationKind,
        annotations: &[Annotation],
        class_span: Span,
    ) -> Result<(), ParseError> {
        // An exception is refused rather than skipped: the annotation would
        // synthesise a trait's methods on a declaration that may implement no
        // trait (E0609), and a dropped annotation is the silence this whole
        // expansion exists to avoid.
        if matches!(kind, DeclarationKind::Exception(_))
            && !self
                .collect_derive_traits(annotations, class_span)?
                .is_empty()
        {
            return Err(self.error_at(messages::ERR_DERIVE_ON_EXCEPTION, class_span));
        }
        if let DeclarationKind::Struct(decl) = kind {
            let traits = self.collect_derive_traits(annotations, class_span)?;
            return self.derive_on_struct(decl, &traits, class_span);
        }
        if let DeclarationKind::Enum(decl) = kind {
            let traits = self.collect_derive_traits(annotations, class_span)?;
            return self.derive_on_enum(decl, &traits, class_span);
        }
        let DeclarationKind::Class(class) = kind else {
            return Ok(());
        };
        let traits = self.collect_derive_traits(annotations, class_span)?;
        if traits.is_empty() {
            return Ok(());
        }
        // `@derive` requires a concrete class: a generic class would need its
        // synthesised members to carry the class's own type arguments, which
        // the derive synthesiser does not thread through.
        if !class.generic_params.is_empty() {
            return Err(self.error_at(messages::ERR_DERIVE_ON_GENERIC_CLASS, class_span));
        }
        for name in traits {
            match DERIVABLES.iter().find(|d| d.name == name) {
                Some(d) => (d.synthesise)(self, class, class_span)?,
                None => return Err(self.error_at(&self.unknown_trait_msg(&name), class_span)),
            }
        }
        Ok(())
    }

    /// "`X` is not a derivable trait (derivable: Eq, Ord, Hashable)" — the
    /// available set is read off the registry so the message never drifts.
    fn unknown_trait_msg(&self, name: &str) -> String {
        let available: Vec<&str> = DERIVABLES.iter().map(|d| d.name).collect();
        format!(
            "`{name}` is not a derivable trait (derivable: {})",
            available.join(", ")
        )
    }

    /// Collect the trait names listed across every `@derive(...)` annotation.
    /// Both `@derive(Eq)` (positional identifier) and `@derive(Eq, Ord)` are
    /// supported. A non-identifier argument (`@derive("Eq")`, `@derive(1)`)
    /// cannot name a trait, so it is rejected here rather than silently
    /// dropped; the diagnostic is attributed to the class declaration.
    fn collect_derive_traits(
        &self,
        annotations: &[Annotation],
        class_span: Span,
    ) -> Result<Vec<String>, ParseError> {
        let mut out = Vec::new();
        for a in annotations.iter().filter(|a| a.name == DERIVE) {
            for arg in &a.args {
                let expr = match arg {
                    AnnotationArg::Positional(e) => e,
                    AnnotationArg::Named { value, .. } => value,
                };
                match &expr.kind {
                    ExpressionKind::Identifier(name) => out.push(name.clone()),
                    _ => return Err(self.error_at(messages::ERR_DERIVE_ARG_NOT_TRAIT, class_span)),
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::declaration::{ClassMember, DeclarationKind};
    use axle_ast::types::AxleType;

    use axle_lexer::tokenize;

    use crate::Parser;

    fn parse(src: &str) -> Result<DeclarationKind, ()> {
        let tokens = tokenize(src).expect("lex");
        let mut parser = Parser::new(tokens);
        parser.parse_declaration().map(|d| d.kind).map_err(|_| ())
    }

    fn method_names(kind: &DeclarationKind) -> Vec<String> {
        let DeclarationKind::Class(c) = kind else {
            return vec![];
        };
        c.members
            .iter()
            .filter_map(|m| match m {
                ClassMember::Method(f) => Some(f.name.clone()),
                _ => None,
            })
            .collect()
    }

    fn trait_names(kind: &DeclarationKind) -> Vec<String> {
        let DeclarationKind::Class(c) = kind else {
            return vec![];
        };
        c.traits
            .iter()
            .filter_map(|t| match t {
                AxleType::Named { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn test_no_derive_leaves_class_untouched() {
        assert!(
            method_names(&parse("class P { x : i32, }").expect("parse")).is_empty(),
            "a class with no @derive gains no method"
        );
    }

    #[test]
    fn test_derive_multiple_traits_injects_each() {
        let kind = parse("@derive(Eq, Ord, Hashable) class P { x : i32, }").expect("parse");
        let methods = method_names(&kind);
        for expected in ["equals", "compareTo", "hashCode"] {
            assert!(
                methods.iter().any(|m| m == expected),
                "deriving Eq+Ord+Hashable must inject `{expected}`"
            );
        }
    }

    #[test]
    fn test_derive_posts_trait_supertype_for_each_trait() {
        let kind = parse("@derive(Eq, Ord, Hashable, ToString, Clone) class P { x : i32, }")
            .expect("parse");
        let traits = trait_names(&kind);
        for expected in ["Eq", "Ord", "Hashable", "ToString", "Clone"] {
            assert!(
                traits.iter().any(|t| t == expected),
                "deriving `{expected}` must post `: {expected}`"
            );
        }
    }

    #[test]
    fn test_derive_unknown_trait_is_error() {
        assert!(
            parse("@derive(Ordish) class P { x : i32, }").is_err(),
            "an unknown derivable trait must be rejected"
        );
    }

    #[test]
    fn test_derive_non_identifier_argument_is_error() {
        // `@derive("Eq")` / `@derive(1)` cannot name a trait — rejected
        // explicitly instead of being silently dropped.
        assert!(
            parse("@derive(\"Eq\") class P { x : i32, }").is_err(),
            "a string-literal derive argument must be rejected"
        );
    }

    #[test]
    fn test_derive_on_generic_class_is_error() {
        assert!(
            parse("@derive(Eq) class Box<T> { pub(file) v : T, }").is_err(),
            "derivation on a generic class is deferred and must be rejected"
        );
    }

    #[test]
    fn test_derive_on_exception_is_error() {
        assert!(
            parse("@derive(Eq) exception Boom { code : i32, }").is_err(),
            "an exception implements no trait, so its @derive must be refused"
        );
    }
}
