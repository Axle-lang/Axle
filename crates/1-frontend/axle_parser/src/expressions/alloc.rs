//! Allocation expressions: `new ClassName(args)`, `malloc<T>(count)`.

use axle_ast::{AxleType, Expression, ExpressionKind};

use axle_lexer::Token;

use crate::error::ParseError;
use crate::parser::Parser;

impl Parser {
    pub(super) fn parse_malloc(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::Malloc)?;

        // Parse optional type parameter <T>
        let target_type = if self.match_token(&Token::Less) {
            let ty = self.parse_type()?;
            self.expect_generic_close()?;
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

    /// Parse `sizeof<T>()`.
    ///
    /// The type argument is required. `sizeof()` with the type inferred
    /// from context would be a size the reader cannot see, at the one
    /// place a wrong size is a silent corruption — so it is spelled.
    pub(super) fn parse_sizeof(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::SizeOf)?;
        self.expect(Token::Less)?;
        let target_type = self.parse_type()?;
        self.expect_generic_close()?;
        self.expect(Token::LParen)?;
        self.expect(Token::RParen)?;
        Ok(self.make_expr(ExpressionKind::SizeOf(target_type), start))
    }

    /// Parse `offsetof(T, field)`.
    ///
    /// The field is an identifier in argument position and is **not** an
    /// expression: a record's field is not a binding in scope, so parsing
    /// one would resolve a name that does not exist and report on the
    /// wrong thing.
    pub(super) fn parse_offsetof(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::OffsetOf)?;
        self.expect(Token::LParen)?;
        let target_type = self.parse_type()?;
        self.expect(Token::Comma)?;
        let field = self.expect_identifier()?;
        self.expect(Token::RParen)?;
        Ok(self.make_expr(ExpressionKind::OffsetOf { target_type, field }, start))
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
