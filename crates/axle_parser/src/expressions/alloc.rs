//! Allocation expressions: `new ClassName(args)`, `malloc<T>(count)`.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{AxleType, Expression, ExpressionKind};
use axle_lexer::Token;

impl Parser {
    pub(super) fn parse_malloc(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::Malloc)?;

        // Parse optional type parameter <T>
        let target_type = if self.match_token(&Token::Less) {
            let ty = self.parse_type()?;
            self.expect(Token::Greater)?;
            ty
        } else {
            // If no type specified, use inferred type
            AxleType::Inferred
        };

        self.expect(Token::LParen)?;
        let count = self.parse_expression()?;
        self.expect(Token::RParen)?;
        Ok(self.make_expr(
            ExpressionKind::Malloc {
                target_type,
                count: Box::new(count),
            },
            start,
        ))
    }

    /// Parse `new ClassName(args)` or `new shared ClassName(args)`.
    pub(super) fn parse_new(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::New)?;
        let shared = self.match_token(&Token::Shared);
        let class_name = self.expect_identifier()?;
        let generic_args = self.maybe_parse_type_args()?;
        let args = self.parse_call_args()?;
        Ok(self.make_expr(
            ExpressionKind::New {
                class_name,
                args,
                generic_args,
                shared,
            },
            start,
        ))
    }
}
