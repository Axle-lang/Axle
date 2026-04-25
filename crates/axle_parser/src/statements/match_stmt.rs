//! Parse `match` statements.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_lexer::Token;
use axle_ast::{Statement, StatementKind};

impl Parser {
    pub(super) fn parse_match(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Match)?;

        // Parentheses are optional: match (expr) or match expr
        let has_parens = self.match_token(&Token::LParen);
        let value = self.parse_expression()?;
        if has_parens {
            self.expect(Token::RParen)?;
        }

        self.expect(Token::LBrace)?;
        let arms = self.parse_match_arms(true)?;
        self.expect(Token::RBrace)?;

        let span = start.merge(self.previous_span());
        let match_expr = self.make_expr(
            axle_ast::ExpressionKind::Match {
                value: Box::new(value),
                arms,
            },
            span,
        );
        Ok(self.make_stmt(StatementKind::Expression(match_expr), span))
    }

}
