//! `@derive(ToString)` — a readable `Class(f1, f2, …)` rendering.
//!
//! Synthesises `fn toString() : string` building the template
//! `"Class(<f1>, <f2>, …)"`; the embedded field expressions acquire the
//! usual `*ToString` coercion, so any field whose type renders to a string
//! works (`"Class()"` for a field-less class).

use axle_ast::declaration::ClassDecl;
use axle_ast::expression::{Expression, StringPart};
use axle_ast::types::AxleType;

use super::build::{field_names, has_method, implement_trait};
use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

impl Parser {
    /// Inject the derived `toString` method. Errors on a collision with a
    /// hand-written `toString`.
    pub(super) fn derive_tostring(
        &mut self,
        class: &mut ClassDecl,
        span: axle_ast::Span,
    ) -> Result<(), ParseError> {
        if has_method(class, "toString") {
            return Err(self.error_at(messages::ERR_DERIVE_TOSTRING_COLLISION, span));
        }
        let class_name = class.name.clone();
        let fields = field_names(class);
        let body = self.tostring_body(&class_name, &fields, span);
        self.synth_method_returning(class, "toString", None, AxleType::String, body, span);
        implement_trait(class, "ToString");
        Ok(())
    }

    /// Template `"Class(f1, f2, …)"` — fields interleaved with `", "`.
    fn tostring_body(
        &mut self,
        class_name: &str,
        fields: &[String],
        span: axle_ast::Span,
    ) -> Expression {
        let mut parts: Vec<StringPart> = vec![StringPart::Literal(format!("{class_name}("))];
        for (i, f) in fields.iter().enumerate() {
            if i > 0 {
                parts.push(StringPart::Literal(", ".to_string()));
            }
            let self_obj = self.synth_self(span);
            let field = self.synth_field(self_obj, f, span);
            parts.push(StringPart::Expression(Box::new(field)));
        }
        parts.push(StringPart::Literal(")".to_string()));
        self.synth_interpolation(parts, span)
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

    fn has_to_string(kind: &DeclarationKind) -> bool {
        let DeclarationKind::Class(c) = kind else {
            return false;
        };
        c.members
            .iter()
            .any(|m| matches!(m, ClassMember::Method(f) if f.name == "toString"))
    }

    #[test]
    fn test_derive_tostring_synthesises_to_string() {
        let kind = parse("@derive(ToString) class P { x : i32, y : i32, }").expect("parse");
        assert!(
            has_to_string(&kind),
            "derive(ToString) must inject a `toString` method"
        );
    }

    #[test]
    fn test_derive_tostring_collision_is_error() {
        let src =
            "@derive(ToString) class P { x : i32, fn toString(self) : string { return \"\"; } }";
        assert!(parse(src).is_err(), "a hand-written `toString` must clash");
    }
}
