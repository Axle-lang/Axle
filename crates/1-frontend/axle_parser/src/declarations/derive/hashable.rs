//! `@derive(Hashable)` — a polynomial field hash.
//!
//! Synthesises `fn hashCode() : i64` folding the fields as
//! `acc = acc * 31 + (field as i64)` from a seed of `17` (just the seed for
//! a field-less class). Operands are cast to `i64` so the arithmetic stays
//! in one width. Fields must be `i64`-castable (the numeric case); a
//! non-numeric field surfaces as an `as`-cast error downstream.

use axle_ast::declaration::ClassDecl;
use axle_ast::expression::{BinaryOp, Expression};
use axle_ast::types::AxleType;

use super::build::{field_names, has_method, implement_trait};
use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

/// The trait `@derive(Hashable)` implements.
pub(super) const TRAIT: &str = "Hashable";
/// The method it synthesises.
pub(super) const METHOD: &str = "hashCode";
/// The value the fold starts from, and a field-less declaration's hash.
const SEED: i64 = 17;
/// The multiplier folded between two terms.
pub(super) const FACTOR: i64 = 31;

impl Parser {
    /// Inject the derived `hashCode` method. Errors on a collision with a
    /// hand-written `hashCode`.
    pub(super) fn derive_hashable(
        &mut self,
        class: &mut ClassDecl,
        span: axle_ast::Span,
    ) -> Result<(), ParseError> {
        if has_method(class, METHOD) {
            return Err(self.error_at(messages::ERR_DERIVE_HASHABLE_COLLISION, span));
        }
        let fields = field_names(class);
        let body = self.hash_body(&fields, span);
        self.synth_method_returning(class, METHOD, None, AxleType::I64, body, span);
        implement_trait(class, TRAIT);
        Ok(())
    }

    /// `((17 * 31 + (self.f1 as i64)) * 31 + (self.f2 as i64)) …`, all in
    /// `i64`. The seed alone when the class is field-less.
    pub(super) fn hash_body(&mut self, fields: &[String], span: axle_ast::Span) -> Expression {
        let mut acc = self.i64_lit(SEED, span);
        for f in fields {
            let times = self.i64_lit(FACTOR, span);
            let prod = self.synth_binary(acc, BinaryOp::Mul, times, span);
            let self_obj = self.synth_self(span);
            let field = self.synth_field(self_obj, f, span);
            let field_i64 = self.synth_cast(field, AxleType::I64, span);
            acc = self.synth_binary(prod, BinaryOp::Add, field_i64, span);
        }
        acc
    }

    /// An `i64`-typed integer literal (`<v> as i64`) — integer literals
    /// default to `i32`, so the cast keeps the fold in one width.
    pub(super) fn i64_lit(&mut self, v: i64, span: axle_ast::Span) -> Expression {
        let lit = self.synth_int(i128::from(v), span);
        self.synth_cast(lit, AxleType::I64, span)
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

    fn has_hash(kind: &DeclarationKind) -> bool {
        let DeclarationKind::Class(c) = kind else {
            return false;
        };
        c.members
            .iter()
            .any(|m| matches!(m, ClassMember::Method(f) if f.name == "hashCode"))
    }

    #[test]
    fn test_derive_hashable_synthesises_hash_code() {
        let kind = parse("@derive(Hashable) class P { x : i32, y : i32, }").expect("parse");
        assert!(
            has_hash(&kind),
            "derive(Hashable) must inject a `hashCode` method"
        );
    }

    #[test]
    fn test_derive_hashable_collision_is_error() {
        let src = "@derive(Hashable) class P { x : i32, fn hashCode(self) : i64 { return 0; } }";
        assert!(parse(src).is_err(), "a hand-written `hashCode` must clash");
    }
}
