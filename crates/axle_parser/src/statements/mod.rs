//! Statement parsing — control flow, loops, exception handling, and
//! variable declarations.
//!
//! The central `parse_statement` dispatcher delegates to thematic
//! submodules:
//! - [`if_stmt`] — `if` / `else`
//! - [`loops`] — `for`, `while`, `do-while`, `for-of`, `for-in`
//! - [`switch`] — `switch` with `case`/`default`
//! - [`match_stmt`] — `match` as a statement
//! - [`throw_try`] — `throw`, `try-catch`, `try-with-resources`
//! - [`jumps`] — `return`, `defer`, `unset`, `free`, `synchronized`
//! - [`variables`] — variable declarations

pub(crate) mod variables;

mod if_stmt;
mod jumps;
mod loops;
mod match_stmt;
mod switch;
mod throw_try;

#[cfg(test)]
mod tests;

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{Block, Statement, StatementKind, VectorizeHint};
use axle_lexer::Token;

impl Parser {
    /// Parse statement - dispatcher.
    pub fn parse_statement(&mut self) -> Result<Statement, ParseError> {
        let start = self.current_span();

        match self.peek() {
            Token::LBrace => {
                let block = self.parse_block()?;
                Ok(self.make_stmt(
                    StatementKind::Block(Box::new(block)),
                    start.merge(self.previous_span()),
                ))
            }
            Token::If => self.parse_if(),
            Token::For => self.parse_for_or_foreach(None),
            Token::While => self.parse_while(None),
            Token::Do => self.parse_do_while(None),
            Token::At => self.parse_annotated_loop_statement(),
            Token::Switch => self.parse_switch(),
            Token::Match => self.parse_match(),
            Token::Break => {
                self.advance();
                self.match_token(&Token::Semicolon);
                Ok(self.make_stmt(StatementKind::Break, start.merge(self.previous_span())))
            }
            Token::Continue => {
                self.advance();
                self.match_token(&Token::Semicolon);
                Ok(self.make_stmt(StatementKind::Continue, start.merge(self.previous_span())))
            }
            Token::Return => self.parse_return(),
            Token::Defer => self.parse_defer(),
            Token::Unset => self.parse_unset(),
            Token::Throw => self.parse_throw(),
            Token::Try => self.parse_try(),
            Token::Synchronized => self.parse_synchronized(),
            Token::Free => self.parse_free(),
            Token::Super => {
                self.advance();
                let args = self.parse_call_args()?;
                self.match_token(&Token::Semicolon);
                Ok(self.make_stmt(
                    StatementKind::SuperCall { args },
                    start.merge(self.previous_span()),
                ))
            }
            _ if self.is_variable_decl_start() => {
                let decl = self.parse_variable_decl()?;
                Ok(self.make_stmt(
                    StatementKind::VariableDecl(decl),
                    start.merge(self.previous_span()),
                ))
            }
            Token::Fn
            | Token::Class
            | Token::Struct
            | Token::Interface
            | Token::Enum
            | Token::TypeAlias => {
                let decl = self.parse_declaration()?;
                Ok(self.make_stmt(
                    StatementKind::Declaration(decl),
                    start.merge(self.previous_span()),
                ))
            }
            _ => {
                let expr = self.parse_expression()?;
                self.match_token(&Token::Semicolon);
                Ok(self.make_stmt(
                    StatementKind::Expression(expr),
                    start.merge(self.previous_span()),
                ))
            }
        }
    }

    /// Parse a `@vectorize` / `@vectorize(disable)` annotation followed
    /// by a `for` / `while` / `do-while` loop. Other annotation
    /// targets aren't valid (statement-level decorators only apply to
    /// loops in the MVP) — they surface as `ParseError::Generic`
    /// rather than silently producing an un-annotated statement.
    fn parse_annotated_loop_statement(&mut self) -> Result<Statement, ParseError> {
        let hint = self.parse_vectorize_annotation()?;
        match self.peek() {
            Token::For => self.parse_for_or_foreach(Some(hint)),
            Token::While => self.parse_while(Some(hint)),
            Token::Do => self.parse_do_while(Some(hint)),
            _ => Err(self
                .error("`@vectorize` / `@vectorize(disable)` must precede a `for`, `while`, or `do` loop")),
        }
    }

    /// Parse `@vectorize` or `@vectorize(disable)` and return the
    /// resulting hint. Caller positions on the `@` token.
    fn parse_vectorize_annotation(&mut self) -> Result<VectorizeHint, ParseError> {
        self.expect(Token::At)?;
        let name = match self.peek() {
            Token::Identifier(s) => s.clone(),
            _ => {
                return Err(
                    self.error("expected an annotation name (e.g. `vectorize`) after `@`")
                );
            }
        };
        self.advance(); // consume identifier
        if name != "vectorize" {
            return Err(self.error(
                "unknown loop annotation; only `@vectorize` / `@vectorize(disable)` are supported",
            ));
        }
        if !self.match_token(&Token::LParen) {
            return Ok(VectorizeHint::Enable);
        }
        let arg = match self.peek() {
            Token::Identifier(s) => s.clone(),
            _ => {
                return Err(
                    self.error("expected `disable` inside `@vectorize(...)` argument list")
                );
            }
        };
        self.advance();
        if arg != "disable" {
            return Err(self.error(
                "unknown `@vectorize` argument; only `disable` is supported in this MVP",
            ));
        }
        self.expect(Token::RParen)?;
        Ok(VectorizeHint::Disable)
    }

    /// Parse block `{ statements }`.
    pub fn parse_block(&mut self) -> Result<Block, ParseError> {
        let start = self.current_span();
        self.expect(Token::LBrace)?;

        let mut statements = vec![];
        while !self.check(&Token::RBrace) && !self.is_at_end() {
            statements.push(self.parse_statement()?);
        }

        self.expect(Token::RBrace)?;
        Ok(Block::new(statements, start.merge(self.previous_span())))
    }
}
