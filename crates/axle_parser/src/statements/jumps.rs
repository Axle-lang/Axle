//! Single-line jump/side-effect statements: `return`, `defer`, `unset`,
//! `free`, `synchronized`.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_lexer::Token;
use axle_ast::{Statement, StatementKind};

impl Parser {
    pub(super) fn parse_return(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Return)?;

        let expr = if self.check(&Token::Semicolon) {
            None
        } else {
            Some(self.parse_expression()?)
        };

        self.expect(Token::Semicolon)?;
        Ok(self.make_stmt(
            StatementKind::Return(expr),
            start.merge(self.previous_span()),
        ))
    }

    pub(super) fn parse_defer(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Defer)?;

        let stmt = if self.check(&Token::LBrace) {
            let block = self.parse_block()?;
            Box::new(self.make_stmt(
                StatementKind::Block(Box::new(block)),
                start.merge(self.previous_span()),
            ))
        } else {
            Box::new(self.parse_statement()?)
        };

        Ok(self.make_stmt(
            StatementKind::Defer(stmt),
            start.merge(self.previous_span()),
        ))
    }

    pub(super) fn parse_unset(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Unset)?;
        let var_name = self.expect_identifier()?;
        // Semicolon is optional (for newline-based syntax)
        self.match_token(&Token::Semicolon);
        Ok(self.make_stmt(
            StatementKind::Unset(var_name),
            start.merge(self.previous_span()),
        ))
    }

    pub(super) fn parse_synchronized(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Synchronized)?;

        let lock = if self.match_token(&Token::LParen) {
            let expr = self.parse_expression()?;
            self.expect(Token::RParen)?;
            Some(Box::new(expr))
        } else {
            None
        };

        let body = self.parse_block()?;

        Ok(self.make_stmt(StatementKind::Synchronized { lock, body }, start))
    }

    pub(super) fn parse_free(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Free)?;
        self.expect(Token::LParen)?;
        let expr = self.parse_expression()?;
        self.expect(Token::RParen)?;
        self.expect(Token::Semicolon)?;

        Ok(self.make_stmt(StatementKind::Free(expr), start.merge(self.previous_span())))
    }
}
