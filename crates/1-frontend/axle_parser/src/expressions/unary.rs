//! Prefix forms that are a sign or a word followed by one operand: `-x`, `!x`,
//! `~x`, `*p`, `&x`, `++i`, `--i`, `...a`, `spawn f(x)`.
//!
//! Entry: the cursor on the sign or the word. Exit: the node wrapping the
//! operand. The unary operators and the pointer or increment forms take an
//! operand at prefix binding power, so `-a.b` negates the whole postfix chain
//! and `-a + b` does not reach the `+`; `...` and `spawn` take a whole
//! expression.

use axle_ast::expression::{Expression, ExpressionKind, UnaryOp, PREFIX_BINDING_POWER};
use axle_ast::Span;

use crate::error::ParseError;
use crate::parser::Parser;

impl Parser {
    /// Parse a unary operation.
    pub(super) fn parse_unary(
        &mut self,
        op: UnaryOp,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance();
        let operand = self.parse_expression_bp(PREFIX_BINDING_POWER)?;
        Ok(self.make_expr(
            ExpressionKind::Unary {
                op,
                operand: Box::new(operand),
            },
            start,
        ))
    }

    /// A form that is a word or sign followed by one operand binding like a
    /// unary operator: `*p`, `&x`, `++i`, `--i`.
    pub(super) fn parse_operand_form(
        &mut self,
        wrap: fn(Box<Expression>) -> ExpressionKind,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance();
        let operand = self.parse_expression_bp(PREFIX_BINDING_POWER)?;
        Ok(self.make_expr(wrap(Box::new(operand)), start))
    }

    /// A form that is a word or sign followed by a whole expression:
    /// `...a`, `spawn f(x)`.
    pub(super) fn parse_whole_expression_form(
        &mut self,
        wrap: fn(Box<Expression>) -> ExpressionKind,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance();
        let operand = self.parse_expression()?;
        Ok(self.make_expr(wrap(Box::new(operand)), start))
    }
}
