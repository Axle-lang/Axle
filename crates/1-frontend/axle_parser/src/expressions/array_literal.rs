//! Array literals: `[a, b, c]`, with `...expr` spread elements.
//!
//! Entry: the cursor on `[`. Exit: the cursor after the closing `]`. The
//! sized constructor `T[count]` is `primitive_type.rs`'s.

use axle_ast::expression::{Expression, ExpressionKind};
use axle_lexer::Token;

use crate::error::ParseError;
use crate::parser::Parser;

impl Parser {
    /// Parse array literal: `[a, b, c]`. An element may be a `...expr` spread
    /// (`[a, ...arr, b]`), wrapped in [`ExpressionKind::Spread`] — sema splices
    /// its array source's elements into the result.
    ///
    /// Bulk initialisers use the typed constructor `T[count]` (or
    /// `T[count](value)`) — see [`Self::parse_typed_array_constructor`].
    pub(super) fn parse_array_literal(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::LBracket)?;
        let mut elements = vec![];

        while !self.check(&Token::RBracket) {
            elements.push(self.parse_array_element()?);
            if !self.match_token(&Token::Comma) {
                break;
            }
        }

        self.expect(Token::RBracket)?;
        Ok(self.make_expr(ExpressionKind::ArrayInit(elements), start))
    }

    /// Parse one array-literal element: a `...expr` spread or a plain
    /// expression. Sema rejects a spread that reaches any other position
    /// (E0735).
    fn parse_array_element(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        match self.check(&Token::DotDotDot) {
            true => self.parse_whole_expression_form(ExpressionKind::Spread, start),
            false => self.parse_expression(),
        }
    }
}
