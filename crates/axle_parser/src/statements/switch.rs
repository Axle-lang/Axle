//! Parse `switch` statements.

use crate::error::ParseError;
use crate::messages::ERR_EXPECTED_CASE_OR_DEFAULT;
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{Block, Statement, StatementKind, SwitchCase};

impl Parser {
    pub(super) fn parse_switch(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::Switch)?;
        self.expect(Token::LParen)?;
        let value = self.parse_expression()?;
        self.expect(Token::RParen)?;
        self.expect(Token::LBrace)?;

        let mut cases = vec![];
        let mut default = None;

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            if self.match_token(&Token::Case) {
                let case_start = self.current_span();
                let case_value = self.parse_expression()?;
                self.expect(Token::Colon)?;

                let mut body_stmts = vec![];
                while !self.check(&Token::Case)
                    && !self.check(&Token::Default)
                    && !self.check(&Token::RBrace)
                {
                    body_stmts.push(self.parse_statement()?);
                }

                cases.push(SwitchCase {
                    value: case_value,
                    body: Block::new(body_stmts, case_start),
                    span: case_start,
                });
            } else if self.match_token(&Token::Default) {
                self.expect(Token::Colon)?;

                let mut body_stmts = vec![];
                while !self.check(&Token::Case)
                    && !self.check(&Token::Default)
                    && !self.check(&Token::RBrace)
                {
                    body_stmts.push(self.parse_statement()?);
                }

                default = Some(Block::new(body_stmts, self.current_span()));
            } else {
                return Err(self.error(ERR_EXPECTED_CASE_OR_DEFAULT));
            }
        }

        self.expect(Token::RBrace)?;

        Ok(self.make_stmt(
            StatementKind::Switch {
                value,
                cases,
                default,
            },
            start,
        ))
    }

}
