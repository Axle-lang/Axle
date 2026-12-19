//! `@derive(Eq)` — field-by-field structural equality.
//!
//! Synthesises `fn equals(other : Class) : bool` comparing every field with
//! `==`, ANDed together (`true` for a field-less class). Dispatched from
//! [`super`]; the shared node builders live in [`super::build`].

use axle_ast::declaration::ClassDecl;
use axle_ast::expression::{BinaryOp, Expression};
use axle_ast::types::AxleType;

use super::build::{class_self_type, field_names, has_method, implement_trait};
use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

/// The trait `@derive(Eq)` implements.
pub(super) const TRAIT: &str = "Eq";
/// The method it synthesises.
pub(super) const METHOD: &str = "equals";

impl Parser {
    /// Inject the derived `equals` method into `class`. Errors when the
    /// class already defines `equals` by hand (a derived/manual collision).
    pub(super) fn derive_eq(
        &mut self,
        class: &mut ClassDecl,
        span: axle_ast::Span,
    ) -> Result<(), ParseError> {
        if has_method(class, METHOD) {
            return Err(self.error_at(messages::ERR_DERIVE_EQ_COLLISION, span));
        }
        let fields = field_names(class);
        let body = self.eq_body(&fields, span);
        let other_ty = class_self_type(class);
        self.synth_method_returning(class, METHOD, Some(other_ty), AxleType::Boolean, body, span);
        implement_trait(class, TRAIT);
        Ok(())
    }

    /// `self.f1 == other.f1 && self.f2 == other.f2 && …`, or `true` when the
    /// field list is empty.
    pub(super) fn eq_body(&mut self, fields: &[String], span: axle_ast::Span) -> Expression {
        let mut acc: Option<Expression> = None;
        for f in fields {
            let (self_f, other_f) = self.synth_self_other_fields(f, span);
            let cmp = self.synth_binary(self_f, BinaryOp::Eq, other_f, span);
            acc = Some(match acc {
                None => cmp,
                Some(prev) => self.synth_binary(prev, BinaryOp::And, cmp, span),
            });
        }
        match acc {
            Some(e) => e,
            None => self.synth_bool(true, span),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::declaration::{ClassMember, DeclarationKind};

    use axle_lexer::tokenize;

    use crate::Parser;

    fn parse(src: &str) -> Result<DeclarationKind, ()> {
        let tokens = tokenize(src).expect("lex");
        let mut parser = Parser::new(tokens);
        parser.parse_declaration().map(|d| d.kind).map_err(|_| ())
    }

    fn has_equals(kind: &DeclarationKind) -> bool {
        let DeclarationKind::Class(c) = kind else {
            return false;
        };
        c.members
            .iter()
            .any(|m| matches!(m, ClassMember::Method(f) if f.name == "equals"))
    }

    #[test]
    fn test_derive_eq_synthesises_equals_method() {
        let kind = parse("@derive(Eq) class P { x : i32, y : i32, }").expect("parse");
        assert!(
            has_equals(&kind),
            "derive(Eq) must inject an `equals` method"
        );
    }

    #[test]
    fn test_derive_eq_collision_with_manual_equals_is_error() {
        let src =
            "@derive(Eq) class P { x : i32, fn equals(self, other : P) : bool { return true; } }";
        assert!(
            parse(src).is_err(),
            "deriving `Eq` over a hand-written `equals` must be rejected"
        );
    }
}
