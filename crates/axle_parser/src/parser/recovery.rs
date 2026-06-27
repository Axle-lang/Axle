//! Error collection and recovery: `error` / `error_hint`, accumulator
//! management, `synchronize` after a parse error, doc-comment
//! skipping, and the speculative-backtracking `with_speculation`
//! helper.

use super::Parser;
use crate::error::ParseError;
use crate::messages::{ERR_EXPECTED_SEMICOLON, HINT_EXPECTED_SEMICOLON};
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

    /// Consume the statement-terminating `;`, recovering locally when
    /// it is absent.
    ///
    /// The language has no automatic semicolon insertion: a statement
    /// must end with `;`. When the terminator is present it is
    /// consumed. When it is missing, the error is recorded — so
    /// diagnostics still fire and the non-recovering [`crate::parse`]
    /// still rejects the file — but the token stream is left untouched.
    /// Treating the absent `;` as a synthetic terminator lets the
    /// enclosing block keep parsing the following statements instead of
    /// discarding the remainder of the block: one missing `;` costs one
    /// local error, not the rest of the file.
    pub(crate) fn expect_semicolon_recovering(&mut self) {
        if self.check(&Token::Semicolon) {
            self.advance();
        } else {
            // The terminator belongs at the end of the just-parsed
            // statement, so the diagnostic points at that boundary.
            self.add_error(ParseError::with_hint(
                ERR_EXPECTED_SEMICOLON,
                self.previous_span(),
                HINT_EXPECTED_SEMICOLON,
            ));
        }
    }

    /// Synchronise after a statement error *inside a block*: advance to
    /// the next token that can start a statement, or to the block's `}`
    /// / end of input, without consuming that boundary so the enclosing
    /// `parse_block` loop resumes on it.
    ///
    /// Unlike [`Self::synchronize`] (which resyncs to a top-level
    /// declaration for `parse_program` and is left unchanged), this
    /// keeps recovery local to the block. It advances at least one
    /// token first to guarantee forward progress past a token
    /// `parse_statement` cannot begin with, so the loop cannot spin.
    pub(crate) fn synchronize_in_block(&mut self) {
        self.advance();

        while !self.is_at_end() {
            if self.check(&Token::RBrace) || self.starts_statement() {
                return;
            }
            self.advance();
        }
    }

    /// Whether the current token can begin a statement — the resync
    /// target set for [`Self::synchronize_in_block`]. Covers
    /// variable-declaration starts (`let` / `const` / type-led /
    /// identifier-led, via [`Self::is_variable_decl_start`]) plus every
    /// statement-leading keyword and block opener.
    fn starts_statement(&self) -> bool {
        if self.is_variable_decl_start() {
            return true;
        }
        matches!(
            self.peek(),
            Token::Fn
                | Token::Class
                | Token::Struct
                | Token::Interface
                | Token::Enum
                | Token::TypeAlias
                | Token::If
                | Token::For
                | Token::While
                | Token::Do
                | Token::Match
                | Token::Return
                | Token::Throw
                | Token::Try
                | Token::Break
                | Token::Continue
                | Token::Defer
                | Token::Synchronized
                | Token::Free
                | Token::Super
                | Token::This
                | Token::Unsafe
                | Token::LBrace
                | Token::At
        )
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
