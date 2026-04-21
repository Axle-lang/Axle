//! `(…)` disambiguation: paren-grouped expression, tuple literal, or
//! lambda. The "paren or tuple or lambda" entry point commits to one
//! shape by speculation; the individual `try_parse_lambda_*` helpers
//! each attempt a specific layout.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{AxleType, Expression, ExpressionKind, LambdaBody, LambdaParam, Span};

impl Parser {
    pub(super) fn parse_paren_or_tuple_or_lambda(&mut self) -> Result<Expression, ParseError> {
        let start: Span = self.current_span();
        let saved_pos = self.pos();

        // Try lambda
        if let Ok(lambda) = self.try_parse_lambda(start) {
            return Ok(lambda);
        }

        // Backtrack and try parenthesis/tuple
        self.set_pos(saved_pos);
        self.parse_paren_or_tuple()
    }

    /// Try to parse single-parameter lambda: `x => expr`
    pub(super) fn try_parse_lambda_single(&mut self, start: Span) -> Result<Expression, ParseError> {
        if let Token::Identifier(_) = self.peek() {
            let saved_pos = self.pos();
            self.advance();
            if self.check(&Token::FatArrow) {
                self.set_pos(saved_pos);
                let param_name = self.expect_identifier()?;
                self.expect(Token::FatArrow)?;
                let body_expr = self.parse_expression()?;
                return Ok(self.make_expr(
                    ExpressionKind::Lambda {
                        params: vec![LambdaParam {
                            name: param_name,
                            param_type: None,
                        }],
                        body: LambdaBody::Expression(Box::new(body_expr)),
                        is_async: false,
                    },
                    start,
                ));
            }
            self.set_pos(saved_pos);
        }
        Err(self.error(crate::messages::ERR_NOT_A_LAMBDA))
    }

    /// Try to parse multi-parameter lambda: `(x) => expr`, `(x, y) => expr`, `() => expr`
    pub(super) fn try_parse_lambda_multi(&mut self, start: Span) -> Result<Expression, ParseError> {
        if !self.check(&Token::LParen) {
            return Err(self.error(crate::messages::ERR_NOT_A_LAMBDA));
        }

        let saved_pos = self.pos();
        self.advance(); // consume (

        // Try to parse parameter list
        let mut params = vec![];
        let mut is_lambda = false;

        if !self.check(&Token::RParen) {
            // Parse first param
            if let Token::Identifier(first_name) = self.peek() {
                let first_name = first_name.clone();
                self.advance();
                params.push(LambdaParam {
                    name: first_name,
                    param_type: None,
                });

                // Look for comma and more params
                while self.match_token(&Token::Comma) {
                    if let Token::Identifier(name) = self.peek() {
                        let name = name.clone();
                        self.advance();
                        params.push(LambdaParam {
                            name,
                            param_type: None,
                        });
                    } else {
                        self.set_pos(saved_pos);
                        return Err(self.error(crate::messages::ERR_EXPECTED_LAMBDA_PARAM_NAME));
                    }
                }

                // Check if we have => after )
                if self.check(&Token::RParen) {
                    self.advance(); // consume )
                    if self.check(&Token::FatArrow) {
                        is_lambda = true;
                    }
                }
            }
        } else {
            // Empty params () => expr
            self.advance(); // consume )
            if self.check(&Token::FatArrow) {
                is_lambda = true;
            }
        }

        if is_lambda {
            self.expect(Token::FatArrow)?;
            let body_expr = self.parse_expression()?;
            return Ok(self.make_expr(
                ExpressionKind::Lambda {
                    params,
                    body: LambdaBody::Expression(Box::new(body_expr)),
                    is_async: false,
                },
                start,
            ));
        }

        self.set_pos(saved_pos);
        Err(self.error(crate::messages::ERR_NOT_A_LAMBDA))
    }

    /// Try to parse lambda expression (single or multi-param variants)
    pub(super) fn try_parse_lambda(&mut self, start: Span) -> Result<Expression, ParseError> {
        // Try single-param lambda first: x => expr
        if let Ok(expr) = self.try_parse_lambda_single(start) {
            return Ok(expr);
        }

        // Try multi-param lambda: (x, y) => expr or () => expr
        self.try_parse_lambda_multi(start)
    }

    pub(super) fn parse_paren_or_tuple(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::LParen)?;
        let first = self.parse_expression()?;

        if self.match_token(&Token::Comma) {
            // Tuple
            let mut elements = vec![first];
            loop {
                elements.push(self.parse_expression()?);
                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
            self.expect(Token::RParen)?;
            Ok(self.make_expr(ExpressionKind::TupleInit(elements), start))
        } else {
            // Simple grouping
            self.expect(Token::RParen)?;
            Ok(first)
        }
    }

}
