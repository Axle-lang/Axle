//! Parse `throw` and `try-catch` / `try-with-resources` statements.

use crate::error::ParseError;
use crate::messages::ERR_TRY_MUST_HAVE_CATCH;
use crate::parser::Parser;
use axle_lexer::Token;
use axle_ast::{CatchClause, ResourceDecl, Statement, StatementKind};

impl Parser {
    pub(super) fn parse_throw(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Throw)?;
        let expr = self.parse_expression()?;
        // Semicolon is optional (for newline-based syntax)
        self.match_token(&Token::Semicolon);
        Ok(self.make_stmt(StatementKind::Throw(expr), start.merge(self.previous_span())))
    }

    /// Parse try-catch or try-with-resources
    pub(super) fn parse_try(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Try)?;

        // Check for try-with-resources: try (resource declarations)
        if self.check(&Token::LParen) {
            self.advance();
            let mut resources = vec![];

            loop {
                let res_start = self.current_span();
                let name = self.expect_identifier()?;
                self.expect(Token::Colon)?;
                let resource_type = self.parse_type()?;
                self.expect(Token::Assign)?;
                let initializer = self.parse_expression()?;

                resources.push(ResourceDecl {
                    name,
                    resource_type,
                    initializer,
                    span: res_start,
                });

                if !self.match_token(&Token::Semicolon) {
                    break;
                }
            }

            self.expect(Token::RParen)?;
            let body = self.parse_block()?;

            return Ok(self.make_stmt(
                StatementKind::TryResources { resources, body },
                start,
            ));
        }

        // Regular try-catch
        let try_block = self.parse_block()?;
        let mut catches = vec![];

        while self.match_token(&Token::Catch) {
            let catch_start = self.current_span();
            self.expect(Token::LParen)?;
            let exception_type = self.parse_type()?;
            let variable_name = self.expect_identifier()?;
            self.expect(Token::RParen)?;
            let body = self.parse_block()?;

            catches.push(CatchClause {
                exception_type,
                variable_name,
                body,
                span: catch_start,
            });
        }

        if catches.is_empty() {
            return Err(self.error(ERR_TRY_MUST_HAVE_CATCH));
        }

        Ok(self.make_stmt(
            StatementKind::TryCatch { try_block, catches },
            start,
        ))
    }

}
