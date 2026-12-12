//! Parse `match` statements.

use axle_ast::expression::ExpressionKind;
use axle_ast::statement::{Statement, StatementKind};

use axle_lexer::Token;

use crate::error::ParseError;
use crate::parser::Parser;

impl Parser {
    pub(super) fn parse_match(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Match)?;

        // `match type T { … }` in statement position — a compile-time type
        // switch used for its effect (e.g. dispatching to one of several
        // method calls). Delegate to the same parser the expression form
        // uses, then wrap it as an expression statement.
        if self.match_token(&Token::TypeAlias) {
            let match_type = self.parse_match_type_expr(start)?;
            let span = match_type.span;
            return Ok(self.make_stmt(StatementKind::Expression(match_type), span));
        }

        // Parentheses are optional: match (expr) or match expr
        let has_parens = self.match_token(&Token::LParen);
        let value = self.parse_head_expression(has_parens)?;
        if has_parens {
            self.expect(Token::RParen)?;
        }

        self.expect(Token::LBrace)?;
        let arms = self.parse_match_arms(true)?;
        self.expect(Token::RBrace)?;

        let span = start.merge(self.previous_span());
        let match_expr = self.make_expr(
            ExpressionKind::Match {
                value: Box::new(value),
                arms,
            },
            span,
        );
        Ok(self.make_stmt(StatementKind::Expression(match_expr), span))
    }
}
