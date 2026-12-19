//! `@derive(Clone)` — a shallow field-wise copy.
//!
//! Synthesises `fn clone() : Class` returning `new Class(self.f1, self.f2, …)`.
//! It rebuilds the receiver through the class constructor, so the class must
//! expose a positional constructor over its fields in declaration order (the
//! common shape); a divergent constructor surfaces as an arity/type error
//! downstream.

use axle_ast::declaration::ClassDecl;
use axle_ast::expression::Expression;

use super::build::{class_self_type, field_names, has_method, implement_trait};
use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

impl Parser {
    /// Inject the derived `clone` method. Errors on a collision with a
    /// hand-written `clone`.
    pub(super) fn derive_clone(
        &mut self,
        class: &mut ClassDecl,
        span: axle_ast::Span,
    ) -> Result<(), ParseError> {
        if has_method(class, "clone") {
            return Err(self.error_at(messages::ERR_DERIVE_CLONE_COLLISION, span));
        }
        let class_name = class.name.clone();
        let fields = field_names(class);
        let body = self.clone_body(&class_name, &fields, span);
        let ret_ty = class_self_type(class);
        self.synth_method_returning(class, "clone", None, ret_ty, body, span);
        implement_trait(class, "Clone");
        Ok(())
    }

    /// `new Class(self.f1, self.f2, …)`.
    fn clone_body(
        &mut self,
        class_name: &str,
        fields: &[String],
        span: axle_ast::Span,
    ) -> Expression {
        let args: Vec<Expression> = fields
            .iter()
            .map(|f| {
                let self_obj = self.synth_self(span);
                self.synth_field(self_obj, f, span)
            })
            .collect();
        self.synth_new(class_name, args, span)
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

    fn has_clone(kind: &DeclarationKind) -> bool {
        let DeclarationKind::Class(c) = kind else {
            return false;
        };
        c.members
            .iter()
            .any(|m| matches!(m, ClassMember::Method(f) if f.name == "clone"))
    }

    #[test]
    fn test_derive_clone_synthesises_clone() {
        let kind = parse("@derive(Clone) class P { x : i32, y : i32, }").expect("parse");
        assert!(
            has_clone(&kind),
            "derive(Clone) must inject a `clone` method"
        );
    }

    #[test]
    fn test_derive_clone_collision_is_error() {
        let src = "@derive(Clone) class P { x : i32, fn clone(self) : P { return self; } }";
        assert!(parse(src).is_err(), "a hand-written `clone` must clash");
    }
}
