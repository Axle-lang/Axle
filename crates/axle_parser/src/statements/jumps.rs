//! Single-line jump/side-effect statements: `return`, `defer`, `unset`,
//! `free`, `synchronized`.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::Token;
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
        Ok(self.make_stmt(StatementKind::Return(expr), start.merge(self.previous_span())))
    }

    /// Parse defer statement
    pub(super) fn parse_defer(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Defer)?;

        // Can be either a single statement or a block
        let stmt = if self.check(&Token::LBrace) {
            let block = self.parse_block()?;
            // Wrap block in a Block statement
            Box::new(self.make_stmt(StatementKind::Block(Box::new(block)), start.merge(self.previous_span())))
        } else {
            Box::new(self.parse_statement()?)
        };

        Ok(self.make_stmt(StatementKind::Defer(stmt), start.merge(self.previous_span())))
    }

    /// Parse unset statement
    pub(super) fn parse_unset(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Unset)?;
        let var_name = self.expect_identifier()?;
        // Semicolon is optional (for newline-based syntax)
        self.match_token(&Token::Semicolon);
        Ok(self.make_stmt(StatementKind::Unset(var_name), start.merge(self.previous_span())))
    }

    /// Parse throw statement
    pub(super) fn parse_synchronized(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Synchronized)?;

        let lock = if self.check(&Token::LParen) {
            self.advance(); // consume LParen
            let expr = self.parse_expression()?;
            self.expect(Token::RParen)?;
            Some(Box::new(expr))
        } else {
            None
        };

        let body = self.parse_block()?;

        Ok(self.make_stmt(
            StatementKind::Synchronized { lock, body },
            start,
        ))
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
