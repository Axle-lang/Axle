//! `(…)` disambiguation: paren-grouped expression, tuple literal, or
//! lambda. The "paren or tuple or lambda" entry point commits to one
//! shape by speculation; the individual `try_parse_lambda_*` helpers
//! each attempt a specific layout.

use axle_ast::expression::{Expression, ExpressionKind, LambdaBody, LambdaParam};
use axle_ast::Span;

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages;
use crate::parser::{Parser, Speculation};

impl Parser {
    pub(super) fn parse_paren_or_tuple_or_lambda(&mut self) -> Result<Expression, ParseError> {
        let start: Span = self.current_span();
        match self.with_speculation(|p| p.try_parse_lambda(start)) {
            Speculation::Fit(lambda) => Ok(lambda),
            // A refusal is the author's fault, not a shape this `(` turned out
            // not to be: the fallback would report "expected `)`" at the
            // parameter list, blaming a token nobody wrote.
            Speculation::Refused(e) => Err(e),
            Speculation::NoFit => self.parse_paren_or_tuple(),
        }
    }

    fn finish_lambda(
        &mut self,
        params: Vec<LambdaParam>,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.expect_arm_arrow()?;
        // `=> { … }` is a block body (statements + an optional trailing
        // result); anything else is a single expression body.
        let body = if self.check(&Token::LBrace) {
            LambdaBody::Block(self.parse_block()?)
        } else {
            LambdaBody::Expression(Box::new(self.parse_expression()?))
        };
        Ok(self.make_expr(
            ExpressionKind::Lambda {
                params,
                body,
                is_async: false,
            },
            start,
        ))
    }

    /// Try to parse single-parameter lambda: `x => expr`
    pub(super) fn try_parse_lambda_single(
        &mut self,
        start: Span,
    ) -> Result<Expression, ParseError> {
        if !matches!(self.peek(), Token::Identifier(_))
            || !matches!(self.peek_ahead(1), Token::FatArrow)
        {
            return Err(self.error(messages::ERR_NOT_A_LAMBDA));
        }
        let name = self.expect_identifier()?;
        self.finish_lambda(
            vec![LambdaParam {
                name,
                param_type: None,
            }],
            start,
        )
    }

    /// Try to parse multi-parameter lambda: `(x) => expr`, `(x, y) => expr`, `() => expr`
    pub(super) fn try_parse_lambda_multi(&mut self, start: Span) -> Result<Expression, ParseError> {
        if !self.check(&Token::LParen) {
            return Err(self.error(messages::ERR_NOT_A_LAMBDA));
        }
        match self.with_speculation(|p| {
            p.advance();
            let mut params = vec![];
            if !p.check(&Token::RParen) {
                loop {
                    let Token::Identifier(name) = p.peek() else {
                        return Err(p.error(messages::ERR_EXPECTED_LAMBDA_PARAM_NAME));
                    };
                    let name = name.clone();
                    p.advance();
                    // An optional `: type` annotation — `(x : i32) => …`.
                    // Untyped params (`(x, y) => …`) infer their type from
                    // the expected function type at the call site.
                    let param_type = if p.match_token(&Token::Colon) {
                        Some(p.parse_type()?)
                    } else {
                        None
                    };
                    params.push(LambdaParam { name, param_type });
                    if !p.match_token(&Token::Comma) {
                        break;
                    }
                }
            }
            p.expect(Token::RParen)?;
            if !p.check(&Token::FatArrow) {
                return Err(p.error(messages::ERR_NOT_A_LAMBDA));
            }
            p.finish_lambda(params, start)
        }) {
            Speculation::Fit(lambda) => Ok(lambda),
            Speculation::Refused(e) => Err(e),
            Speculation::NoFit => Err(self.error(messages::ERR_NOT_A_LAMBDA)),
        }
    }

    /// Try to parse lambda expression (single or multi-param variants)
    pub(super) fn try_parse_lambda(&mut self, start: Span) -> Result<Expression, ParseError> {
        if let Ok(expr) = self.try_parse_lambda_single(start) {
            return Ok(expr);
        }
        self.try_parse_lambda_multi(start)
    }

    pub(super) fn parse_paren_or_tuple(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::LParen)?;
        let first = self.parse_expression()?;

        if self.match_token(&Token::Comma) {
            let mut elements = vec![first];
            loop {
                // A trailing comma closes the list — `(a, b,)` — as it does in
                // an array literal, a struct literal and a destructuring
                // binding. Without this the element after the comma is `)`,
                // which is not an expression.
                if self.check(&Token::RParen) {
                    break;
                }
                elements.push(self.parse_expression()?);
                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
            self.expect(Token::RParen)?;
            Ok(self.make_expr(ExpressionKind::TupleInit(elements), start))
        } else {
            self.expect(Token::RParen)?;
            // Record the grouping so the formatter keeps the author's
            // parentheses; the flag is cosmetic and ignored by sema/codegen.
            Ok(first.into_parenthesized())
        }
    }
}
