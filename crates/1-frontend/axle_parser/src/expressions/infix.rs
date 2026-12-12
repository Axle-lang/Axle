//! Infix operator parsers: binary, assignment, compound assignment,
//! ternary, cast (`as`), type-check (`is` / `!is`).

use axle_ast::expression::{Expression, ExpressionKind, UnaryOp};
use axle_ast::Span;

use axle_lexer::Token;

use crate::error::ParseError;
use crate::operator::compound_to_binary_op;
use crate::parser::Parser;

impl Parser {
    /// Dispatch infix operator: routes to specific handler based on token kind.
    pub(super) fn parse_infix(
        &mut self,
        left: Expression,
        token: Token,
        r_bp: u8,
        start: Span,
    ) -> Result<Expression, ParseError> {
        match token {
            Token::Question => self.parse_infix_ternary(left, r_bp, start),
            Token::As => self.parse_infix_cast(left, start),
            Token::Is => self.parse_infix_type_check(left, false, start),
            Token::NotIs => self.parse_infix_type_check(left, true, start),
            Token::Assign => self.parse_infix_assignment(left, r_bp, start),
            Token::PlusAssign
            | Token::MinusAssign
            | Token::StarAssign
            | Token::SlashAssign
            | Token::PercentAssign
            | Token::AmpAssign
            | Token::PipeAssign
            | Token::CaretAssign
            | Token::ShlAssign
            | Token::ShrAssign
            | Token::UShrAssign
            | Token::AndAssign
            | Token::OrAssign
            | Token::CoalesceAssign => self.parse_infix_compound_assign(left, token, r_bp, start),
            _ => self.parse_infix_binary(left, token, r_bp, start),
        }
    }

    pub(super) fn parse_infix_ternary(
        &mut self,
        condition: Expression,
        r_bp: u8,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance(); // consume '?'
        let then_expr = self.parse_expression_bp(0)?;
        self.expect(Token::Colon)?;
        let else_expr = self.parse_expression_bp(r_bp)?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::Ternary {
                condition: Box::new(condition),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
            span,
        ))
    }

    pub(super) fn parse_infix_cast(
        &mut self,
        expr: Expression,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance(); // consume 'as'
        let target_type = self.parse_type()?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::Cast {
                expr: Box::new(expr),
                target_type,
            },
            span,
        ))
    }

    /// Parse `expr is Type` or `expr !is Type` (negated = true for !is).
    pub(super) fn parse_infix_type_check(
        &mut self,
        expr: Expression,
        negated: bool,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance(); // consume 'is' or '!is'
        let check_type = self.parse_type()?;
        let span = start.merge(self.previous_span());
        let type_check = self.make_expr(
            ExpressionKind::TypeCheck {
                expr: Box::new(expr),
                check_type,
            },
            span,
        );
        if negated {
            Ok(self.make_expr(
                ExpressionKind::Unary {
                    op: UnaryOp::LogicalNot,
                    operand: Box::new(type_check),
                },
                span,
            ))
        } else {
            Ok(type_check)
        }
    }

    pub(super) fn parse_infix_assignment(
        &mut self,
        target: Expression,
        r_bp: u8,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance(); // consume '='
        let value = self.parse_expression_bp(r_bp)?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::Assignment {
                target: Box::new(target),
                value: Box::new(value),
            },
            span,
        ))
    }

    pub(super) fn parse_infix_compound_assign(
        &mut self,
        target: Expression,
        token: Token,
        r_bp: u8,
        start: Span,
    ) -> Result<Expression, ParseError> {
        // The parse_infix dispatch guard only routes compound-assign
        // tokens here; a non-compound token reaching this point is a
        // dispatch-table bug surfaced as a diagnostic, not a panic.
        let Some(op) = compound_to_binary_op(&token) else {
            return Err(ParseError::new(
                format!("expected a compound-assignment operator, got {}", token),
                start,
            ));
        };
        self.advance();
        let value = self.parse_expression_bp(r_bp)?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::CompoundAssignment {
                target: Box::new(target),
                op,
                value: Box::new(value),
            },
            span,
        ))
    }

    pub(super) fn parse_infix_binary(
        &mut self,
        left: Expression,
        token: Token,
        r_bp: u8,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance();
        let op = self.token_to_binary_op_with_span(&token)?;
        let right = self.parse_expression_bp(r_bp)?;
        let span = start.merge(self.previous_span());
        Ok(self.make_expr(
            ExpressionKind::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
            },
            span,
        ))
    }
}
