//! Postfix expression handlers: `.`, `?.`, `[]`, call, `++` / `--`,
//! plus the shared call-argument list parsers.

use axle_ast::expression::{Expression, ExpressionKind};
use axle_ast::Span;

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

impl Parser {
    pub(super) fn parse_postfix_dot(
        &mut self,
        left: Expression,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.advance(); // consume .

        // `expr.0` / `expr.1` — a numeric selector is a tuple element
        // access, not a named field. The lexer never produces a
        // negative `IntLiteral` (a leading `-` is its own token), so
        // the only invalid case here is an index too large for `u32`.
        if let Token::IntLiteral(n) = self.peek() {
            let index_span = self.current_span();
            self.advance();
            let span = start.merge(self.previous_span());
            if !(0..=i128::from(u32::MAX)).contains(&n) {
                return Err(self.error_at(messages::ERR_TUPLE_INDEX_TOO_LARGE, index_span));
            }
            return Ok(self.make_expr(
                ExpressionKind::TupleAccess {
                    object: Box::new(left),
                    index: n as u32,
                },
                span,
            ));
        }
        // `x.0.1` lexes the `0.1` as a single float literal, so a
        // float after `.` can only be this mistake — point the user
        // at the `(x.0).1` form rather than a cryptic parse error.
        if matches!(self.peek(), Token::FloatLiteral(_)) {
            return Err(self.error(messages::ERR_TUPLE_CHAINED_ACCESS_AMBIGUOUS));
        }
        let field = self.expect_identifier()?;
        let field_span = self.previous_span();
        // Check if method call
        if self.check(&Token::LParen) {
            let args = self.parse_call_args()?;
            let span = start.merge(self.previous_span());
            Ok(self.make_expr(
                ExpressionKind::MethodCall {
                    object: Box::new(left),
                    method: field,
                    method_span: field_span,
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
                let field_span = self.previous_span();
                // `expr?.method(args)` — null-guarded method call, the
                // safe-navigation sibling of `expr.method(args)`.
                if self.check(&Token::LParen) {
                    let args = self.parse_call_args()?;
                    let span = start.merge(self.previous_span());
                    return Ok(self.make_expr(
                        ExpressionKind::SafeMethodCall {
                            object: Box::new(left),
                            method: field,
                            method_span: field_span,
                            args,
                            generic_args: vec![],
                        },
                        span,
                    ));
                }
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
                        // A further `::` link names no type: only the head of
                        // a path can be given arguments, and the prefix
                        // parser is what reads them.
                        generic_args: Vec::new(),
                    },
                    span,
                ))
            }
            _ => Err(self.error(messages::ERR_UNEXPECTED_POSTFIX)),
        }
    }

    /// Parse function call arguments (expects to be at LParen)
    pub fn parse_call_args(&mut self) -> Result<Vec<Expression>, ParseError> {
        self.expect(Token::LParen)?;
        self.parse_call_args_content()
    }

    /// Parse argument list content (after LParen has been consumed).
    ///
    /// An argument may carry a **name** — `checker(size: 128, cells: 8)` —
    /// which is wrapped in [`ExpressionKind::NamedArg`] and checked against
    /// the callee's parameter in sema, where the signature is known.
    pub fn parse_call_args_content(&mut self) -> Result<Vec<Expression>, ParseError> {
        let mut args = vec![];
        if !self.check(&Token::RParen) {
            loop {
                args.push(self.parse_call_arg()?);
                if !self.match_token(&Token::Comma) {
                    break;
                }
                // A trailing comma closes the list — `f(a, b,)` — as it does in
                // an array literal, a struct literal and a tuple. Without this
                // the argument after the comma is `)`, which is not an
                // expression.
                if self.check(&Token::RParen) {
                    break;
                }
            }
        }
        self.expect(Token::RParen)?;
        Ok(args)
    }

    /// One argument, named or positional.
    ///
    /// `IDENT :` is the label form and nothing else in argument position: a
    /// bare identifier followed by a colon cannot start an expression, since
    /// `:` is the type-annotation and map-entry separator, neither of which
    /// appears here. So a two-token lookahead settles it with no backtracking.
    fn parse_call_arg(&mut self) -> Result<Expression, ParseError> {
        let Token::Identifier(name) = self.peek().clone() else {
            return self.parse_expression();
        };
        if !matches!(self.peek_ahead(1), Token::Colon) {
            return self.parse_expression();
        }
        let name_span = self.current_span();
        self.advance(); // the name
        self.advance(); // the `:`
        let value = self.parse_expression()?;
        Ok(self.make_expr(
            ExpressionKind::NamedArg {
                name,
                name_span,
                value: Box::new(value),
            },
            name_span,
        ))
    }
}
