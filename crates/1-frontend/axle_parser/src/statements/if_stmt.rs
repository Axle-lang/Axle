//! Parse `if` / `else if` / `else` statements.

use axle_ast::statement::{Statement, StatementKind};

use axle_lexer::Token;

use crate::error::ParseError;
use crate::parser::{Nesting, Parser};

impl Parser {
    /// Parse if statement
    pub(super) fn parse_if(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();
        self.expect(Token::If)?;
        // Parentheses around condition are optional: `if (cond) {` and `if cond {` both work.
        let has_paren = self.match_token(&Token::LParen);
        let condition = self.parse_head_expression(has_paren)?;
        if has_paren {
            self.expect(Token::RParen)?;
        }
        let then_block = self.parse_block()?;

        let (else_block, else_if) = if self.match_token(&Token::Else) {
            if self.check(&Token::If) {
                // else if - parse as nested if statement. The tree nests one level
                // per link, and the link re-enters `parse_if` without going through
                // `parse_statement`, so it is charged to the statement budget here.
                let else_if_stmt = Box::new(self.with_depth(Nesting::Statement, |p| p.parse_if())?);
                (None, Some(else_if_stmt))
            } else {
                // else block
                let else_blk = self.parse_block()?;
                (Some(else_blk), None)
            }
        } else {
            (None, None)
        };

        Ok(self.make_stmt(
            StatementKind::If {
                condition,
                then_block,
                else_block,
                else_if,
            },
            start,
        ))
    }
}
