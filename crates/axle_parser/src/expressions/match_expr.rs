//! `match value { arms }` as an expression.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_lexer::Token;
use axle_ast::{Expression, ExpressionKind};

impl Parser {
    pub(super) fn parse_match_expr(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::Match)?;
        let value = Box::new(self.parse_expression()?);
        self.expect(Token::LBrace)?;
        let arms = self.parse_match_arms(false)?;
        self.expect(Token::RBrace)?;

        Ok(self.make_expr(ExpressionKind::Match { value, arms }, start))
    }
}
