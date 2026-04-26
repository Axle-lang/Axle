//! Error collection and recovery: `error` / `error_hint`, accumulator
//! management, `synchronize` after a parse error, doc-comment
//! skipping, and the speculative-backtracking `with_speculation`
//! helper.

use super::Parser;
use crate::error::ParseError;
use axle_lexer::Token;

impl Parser {
    /// Error helper — builds a `ParseError` at the current span.
    pub fn error(&self, message: &str) -> ParseError {
        ParseError::new(message, self.current_span())
    }

    /// Error with a user-facing hint.
    pub fn error_hint(&self, message: &str, hint: &str) -> ParseError {
        ParseError::with_hint(message, self.current_span(), hint)
    }

    /// Append an error to the accumulator without raising.
    pub fn add_error(&mut self, error: ParseError) {
        self.errors.push(error);
    }

    /// Drain and return collected errors.
    pub fn take_errors(&mut self) -> Vec<ParseError> {
        std::mem::take(&mut self.errors)
    }

    /// Synchronize after an error by advancing until a statement-level
    /// boundary (function/class/declaration start, control-flow
    /// keyword, or `return`).
    pub(crate) fn synchronize(&mut self) {
        self.advance();

        while !self.is_at_end() {
            if matches!(
                self.peek(),
                Token::Fn
                    | Token::Const
                    | Token::Let
                    | Token::Class
                    | Token::If
                    | Token::For
                    | Token::While
                    | Token::Return
            ) {
                return;
            }
            self.advance();
        }
    }

    /// Skip all leading doc comments.
    pub(crate) fn skip_doc_comments(&mut self) {
        while matches!(self.peek(), Token::DocComment(_)) {
            self.advance();
        }
    }

    /// Atomically attempt a speculative parse.
    ///
    /// On failure, rolls back position and discards any errors
    /// accumulated during the attempt. On success, keeps all changes.
    ///
    /// Usage: `self.with_speculation(|p| p.try_parse_foo())?`
    pub(crate) fn with_speculation<F, T>(&mut self, f: F) -> Result<T, ParseError>
    where
        F: FnOnce(&mut Self) -> Result<T, ParseError>,
    {
        let saved_pos = self.pos;
        let saved_error_count = self.errors.len();

        match f(self) {
            Ok(result) => Ok(result),
            Err(e) => {
                // Rollback: restore position and discard speculation errors.
                self.pos = saved_pos;
                self.errors.truncate(saved_error_count);
                Err(e)
            }
        }
    }
}
