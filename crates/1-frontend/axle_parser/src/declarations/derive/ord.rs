//! `@derive(Ord)` — lexicographic ordering.
//!
//! Synthesises `fn compareTo(other : Class) : i32` returning `-1` / `0` /
//! `1`, comparing fields in declaration order: the first field that differs
//! decides, ties fall through to the next (`0` when all fields are equal).
//! Built as a nested ternary so the body is a single `return` (no locals).

use axle_ast::declaration::ClassDecl;
use axle_ast::expression::{BinaryOp, Expression};
use axle_ast::types::AxleType;

use super::build::{class_self_type, field_names, has_method, implement_trait};
use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

impl Parser {
    /// Inject the derived `compareTo` method. Errors on a collision with a
    /// hand-written `compareTo`.
    pub(super) fn derive_ord(
        &mut self,
        class: &mut ClassDecl,
        span: axle_ast::Span,
    ) -> Result<(), ParseError> {
        if has_method(class, "compareTo") {
            return Err(self.error_at(messages::ERR_DERIVE_ORD_COLLISION, span));
        }
        let fields = field_names(class);
        let body = self.ord_body(&fields, span);
        let other_ty = class_self_type(class);
        self.synth_method_returning(
            class,
            "compareTo",
            Some(other_ty),
            AxleType::I32,
            body,
            span,
        );
        implement_trait(class, "Ord");
        Ok(())
    }

    /// `self.f < other.f ? -1 : (self.f > other.f ? 1 : <rest>)`, folded
    /// from the last field outward so earlier fields dominate. The base is
    /// `0` (all fields equal).
    fn ord_body(&mut self, fields: &[String], span: axle_ast::Span) -> Expression {
        let mut acc = self.synth_int(0, span);
        for f in fields.iter().rev() {
            let (self_lt, other_lt) = self.synth_self_other_fields(f, span);
            let lt = self.synth_binary(self_lt, BinaryOp::Less, other_lt, span);
            let (self_gt, other_gt) = self.synth_self_other_fields(f, span);
            let gt = self.synth_binary(self_gt, BinaryOp::Greater, other_gt, span);

            let minus_one = self.synth_int(-1, span);
            let one = self.synth_int(1, span);
            // inner: self.f > other.f ? 1 : <acc>
            let inner = self.synth_ternary(gt, one, acc, span);
            // outer: self.f < other.f ? -1 : inner
            acc = self.synth_ternary(lt, minus_one, inner, span);
        }
        acc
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

    fn has_compare(kind: &DeclarationKind) -> bool {
        let DeclarationKind::Class(c) = kind else {
            return false;
        };
        c.members
            .iter()
            .any(|m| matches!(m, ClassMember::Method(f) if f.name == "compareTo"))
    }

    #[test]
    fn test_derive_ord_synthesises_compare_to() {
        let kind = parse("@derive(Ord) class P { x : i32, y : i32, }").expect("parse");
        assert!(
            has_compare(&kind),
            "derive(Ord) must inject a `compareTo` method"
        );
    }

    #[test]
    fn test_derive_ord_collision_is_error() {
        let src =
            "@derive(Ord) class P { x : i32, fn compareTo(self, other : P) : i32 { return 0; } }";
        assert!(parse(src).is_err(), "a hand-written `compareTo` must clash");
    }
}
