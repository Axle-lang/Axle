//! Postfix expression handlers: `.`, `?.`, `[]`, call, `++` / `--`,
//! plus the shared call-argument list parsers.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{AxleType, Expression, ExpressionKind, Span};

impl Parser {
    pub(super) fn parse_postfix_dot(
        &mut self,
        left: Expression,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance(); // consume .
        let field = self.expect_identifier()?;
        // Check if method call
        if self.check(&Token::LParen) {
            let args = self.parse_call_args()?;
            let span = start.merge(self.previous_span());
            Ok(self.make_expr(
                ExpressionKind::MethodCall {
                    object: Box::new(left),
                    method: field,
                    args,
                    generic_args: vec![],
                },
                span,
            ))
        } else {
            let span = start.merge(self.previous_span());
            Ok(self.make_expr(
                ExpressionKind::FieldAccess {
                    object: Box::new(left),
                    field,
                },
                span,
            ))
        }
    }

    /// Parse postfix operators
    pub(super) fn parse_postfix(&mut self, left: Expression) -> Result<Expression, ParseError> {
        let start = left.span;
        match self.peek().clone() {
            Token::Dot => self.parse_postfix_dot(left, start),
            Token::SafeNav => {
                self.advance();
                let field = self.expect_identifier()?;
                let span = start.merge(self.previous_span());
                Ok(self.make_expr(
                    ExpressionKind::SafeFieldAccess {
                        object: Box::new(left),
                        field,
                    },
                    span,
                ))
            }
            Token::LBracket => {
                self.advance();
                let index = self.parse_expression()?;
                self.expect(Token::RBracket)?;
                let span = start.merge(self.previous_span());
                Ok(self.make_expr(
                    ExpressionKind::IndexAccess {
                        object: Box::new(left),
                        index: Box::new(index),
                    },
                    span,
                ))
            }
            Token::LParen => {
                self.advance(); // consume LParen
                let args = self.parse_call_args_content()?;
                // parse_call_args_content already expects and consumes RParen
                let span = start.merge(self.previous_span());
                Ok(self.make_expr(
                    ExpressionKind::FunctionCall {
                        callee: Box::new(left),
                        args,
                        generic_args: vec![],
                    },
                    span,
                ))
            }
            Token::PlusPlus => {
                self.advance();
                let span = start.merge(self.previous_span());
                Ok(self.make_expr(ExpressionKind::PostIncrement(Box::new(left)), span))
            }
            Token::MinusMinus => {
                self.advance();
                let span = start.merge(self.previous_span());
                Ok(self.make_expr(ExpressionKind::PostDecrement(Box::new(left)), span))
            }
            Token::ColonColon => {
                self.advance();
                let name = self.expect_identifier()?;
                let span = start.merge(self.previous_span());
                Ok(self.make_expr(
                    ExpressionKind::ScopedPath {
                        namespace: Box::new(left),
                        name,
                    },
                    span,
                ))
            }
            _ => Err(self.error(crate::messages::ERR_UNEXPECTED_POSTFIX)),
        }
    }

    /// Parse function call arguments (expects to be at LParen)
    pub fn parse_call_args(&mut self) -> Result<Vec<Expression>, ParseError> {
        self.expect(Token::LParen)?;
        self.parse_call_args_content()
    }

    /// Parse argument list content (after LParen has been consumed)
    pub fn parse_call_args_content(&mut self) -> Result<Vec<Expression>, ParseError> {
        let mut args = vec![];
        if !self.check(&Token::RParen) {
            loop {
                args.push(self.parse_expression()?);
                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
        }
        self.expect(Token::RParen)?;
        Ok(args)
    }

}
