//! Struct-literal parsing — `Name { field: value, x, ..base }`.
//!
//! Whether the `{` after an identifier opens a literal or a block is settled
//! before this module is reached, and settled by **position**: a `{` is a body
//! only at the head of a construct that has one (`if x { }`, `while x { }`,
//! `match x { }`, `for a of xs { }`), and `Parser::brace_opens_block` is true
//! exactly there. Everywhere else the braces are a literal.
//!
//! Reading the braces' *content* instead cannot answer it. A literal written
//! entirely in shorthand carries no colon (`Vec3 { x, y, z }`), and an empty
//! one carries nothing at all — so `Opts { }`, which is what a struct whose
//! fields all have defaults is written as, is indistinguishable from
//! `if flag { }` by content. The parser already knows which construct it is
//! reading; that is the answer, and it does not have to be guessed.

use axle_ast::expression::{Expression, ExpressionKind, FieldInit};
use axle_ast::Span;

use axle_lexer::Token;

use crate::error::ParseError;
use crate::parser::Parser;

impl Parser {
    /// Parse struct initialization — `Name { field: value, … }`, where a
    /// field may be written in **shorthand**: `Name { x, y }` is `Name { x: x,
    /// y: y }`, taking each value from the binding of the same name.
    ///
    /// The shorthand expands here, into the same [`FieldInit`] the long form
    /// produces, so nothing downstream distinguishes the two: an unknown name
    /// is the field-not-found diagnostic it already was, and an undefined
    /// binding is the undefined-variable one. `FieldInit::shorthand` records
    /// which was written, for the formatter.
    ///
    /// An **empty** literal is accepted and means every field takes its
    /// default; a field left without one is the omitted-field diagnostic
    /// (E0743), which is the same answer a partial literal gets and the reason
    /// the emptiness is not judged here.
    pub(super) fn parse_struct_init(
        &mut self,
        name: String,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.expect(Token::LBrace)?;
        let mut fields = vec![];
        let mut spread = None;

        while !self.check(&Token::RBrace) {
            // `..base` — the value the fields this literal does not supply are
            // read from. It closes the list: anything after it would be a
            // field the base was already asked for.
            if self.match_token(&Token::DotDot) {
                spread = Some(Box::new(self.parse_expression()?));
                self.match_token(&Token::Comma);
                break;
            }
            let field_span = self.current_span();
            let field_name = self.expect_identifier()?;
            let long_form = self.match_token(&Token::Colon);
            let value = if long_form {
                self.parse_expression()?
            } else {
                self.make_expr(ExpressionKind::Identifier(field_name.clone()), field_span)
            };
            let span = field_span.merge(self.previous_span());
            fields.push(FieldInit {
                name: field_name,
                value,
                span,
                shorthand: !long_form,
            });
            if !self.match_token(&Token::Comma) {
                break;
            }
        }

        self.expect(Token::RBrace)?;
        Ok(self.make_expr(
            ExpressionKind::StructInit {
                name,
                name_span: start,
                fields,
                spread,
            },
            start,
        ))
    }
}
