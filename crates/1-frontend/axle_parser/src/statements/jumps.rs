//! Single-line jump/side-effect statements: `return`, `defer`, `unset`,
//! `drop`, `synchronized`.

use axle_ast::statement::{Statement, StatementKind};

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages::{ERR_DROP_OPERAND_PARENTHESISED, ERR_SYNCHRONIZED_REQUIRES_LOCK};
use crate::parser::Parser;

impl Parser {
    pub(super) fn parse_return(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Return)?;

        let expr = if self.check(&Token::Semicolon) {
            None
        } else {
            Some(self.parse_expression()?)
        };

        self.expect_semicolon_recovering();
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
        } else if self.at_destructuring_binding() {
            // `defer let (a, b) = f();` binds two names into the deferred
            // statement itself, where nothing can read them. Refused here
            // rather than lowered into bindings nobody reaches, so the
            // author sees the mistake at the spelling that caused it.
            return Err(ParseError::new(
                "a destructuring binding cannot be the whole of a `defer` \
                 — the names it binds would not be readable anywhere. \
                 Write `defer { let (a, b) = …; … }` if the deferred \
                 work needs them.",
                self.current_span(),
            ));
        } else {
            Box::new(self.parse_statement()?)
        };

        Ok(self.make_stmt(
            StatementKind::Defer(stmt),
            start.merge(self.previous_span()),
        ))
    }

    pub(super) fn parse_synchronized(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Synchronized)?;

        if !self.match_token(&Token::LParen) {
            return Err(self.error(ERR_SYNCHRONIZED_REQUIRES_LOCK));
        }
        let lock = self.parse_expression()?;
        self.expect(Token::RParen)?;

        let body = self.parse_block()?;

        Ok(self.make_stmt(
            StatementKind::Synchronized {
                lock: Box::new(lock),
                body,
            },
            start,
        ))
    }

    pub(super) fn parse_drop(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Drop)?;
        if self.check(&Token::LParen) {
            return Err(self.error(ERR_DROP_OPERAND_PARENTHESISED));
        }
        let expr = self.parse_expression()?;
        self.expect_semicolon_recovering();

        Ok(self.make_stmt(StatementKind::Drop(expr), start.merge(self.previous_span())))
    }
}
