//! Error collection and recovery: `error` / `error_hint`, accumulator
//! management, `synchronize` after a parse error, doc-comment
//! skipping, and the speculative-backtracking `with_speculation`
//! helper.

use std::mem;

use axle_lexer::Token;

use super::Parser;
use crate::error::ParseError;
use crate::messages::{ERR_EXPECTED_SEMICOLON, HINT_EXPECTED_SEMICOLON};

impl Parser {
    /// Error helper — builds a `ParseError` at the current span.
    pub fn error(&self, message: &str) -> ParseError {
        ParseError::new(message, self.current_span())
    }

    /// Error helper — builds a `ParseError` at an explicit span. Used when
    /// the diagnostic belongs to a construct already consumed (so the
    /// cursor has moved past it), e.g. a `@derive` failure attributed to
    /// the class declaration rather than the token following it.
    pub fn error_at(&self, message: &str, span: axle_ast::Span) -> ParseError {
        ParseError::new(message, span)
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
        mem::take(&mut self.errors)
    }

    /// Synchronize after a top-level error by advancing until the next
    /// token that can start a declaration. The set spans every
    /// declaration head — `fn` / `class` / `struct` / `interface` /
    /// `enum` / `type` / `use` plus the leading modifiers (`pub`,
    /// `extern`, `async`, `abstract`, `inline`) and an `@` annotation —
    /// so a bad declaration is skipped without also dropping the
    /// well-formed siblings that follow it. `const` / `let` keep their
    /// place for a top-level variable declaration.
    pub(crate) fn synchronize(&mut self) {
        self.advance();

        while !self.is_at_end() {
            if matches!(
                self.peek(),
                Token::Fn
                    | Token::Const
                    | Token::Let
                    | Token::Class
                    | Token::Struct
                    | Token::Trait
                    | Token::Enum
                    | Token::TypeAlias
                    | Token::Use
                    | Token::Pub
                    | Token::Extern
                    | Token::Async
                    | Token::At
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
    /// keeps recovery local to the block. It steps past the offending
    /// token to guarantee forward progress — but never past the block's
    /// own `}`: a missing `;` on the last statement leaves the cursor
    /// exactly on that brace, and consuming it would make `parse_block`'s
    /// closing `expect` fail and discard the whole block (and, for a
    /// function body, the whole function). When already on the `}` the
    /// loop below returns at once, so `parse_block` resumes on it.
    pub(crate) fn synchronize_in_block(&mut self) {
        if !self.check(&Token::RBrace) {
            self.advance();
        }

        while !self.is_at_end() {
            if self.check(&Token::RBrace) || self.at_block_item_start() {
                return;
            }
            self.advance();
        }
    }

    /// Whether the current token can begin a block item — the resync
    /// target set for [`Self::synchronize_in_block`]. Covers
    /// variable-declaration starts (`let` / `const` / type-led /
    /// identifier-led, via [`Self::is_variable_decl_start`]) plus every
    /// statement-leading keyword and block opener.
    fn at_block_item_start(&self) -> bool {
        if self.is_variable_decl_start() {
            return true;
        }
        matches!(
            self.peek(),
            Token::Fn
                | Token::Class
                | Token::Struct
                | Token::Trait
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
                | Token::SelfKw
                | Token::Unsafe
                | Token::LBrace
                | Token::At
        )
    }

    /// Synchronise after a malformed member *inside a type body* (class /
    /// struct / interface / enum): advance to the next token that can start
    /// a member, or to the body's `}` / end of input, without consuming
    /// that boundary so the enclosing body loop resumes on it.
    ///
    /// The type-body analogue of [`Self::synchronize_in_block`]. It steps
    /// past the offending token to guarantee forward progress — but never
    /// past the body's own `}` (consuming it would make the body's closing
    /// `expect` fail and discard the whole type, undoing the per-member
    /// recovery). Keeping recovery local to the body is what stops one stray
    /// character from discarding the whole class — and, transitively, every
    /// reference to it.
    pub(crate) fn synchronize_in_type_body(&mut self) {
        if !self.check(&Token::RBrace) {
            self.advance();
        }

        while !self.is_at_end() {
            if self.check(&Token::RBrace) || self.starts_type_member() {
                return;
            }
            self.advance();
        }
    }

    /// Whether the current token can begin a class / struct / interface /
    /// enum member — the resync target set for
    /// [`Self::synchronize_in_type_body`]. Covers the reserved member
    /// keywords (`constructor`, `drop`), the field/method modifiers, `fn`,
    /// an `@` annotation, and a bare identifier (a field or method name).
    fn starts_type_member(&self) -> bool {
        matches!(
            self.peek(),
            Token::Constructor
                | Token::Drop
                | Token::Fn
                | Token::Pub
                | Token::Static
                | Token::Extern
                | Token::Async
                | Token::Const
                | Token::Readonly
                | Token::At
                | Token::Identifier(_)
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
    /// On failure, rolls back position and discards the errors accumulated
    /// during the attempt — **unless the failure itself is signposted**
    /// ([`ParseError::is_signposted`]), in which case the signposted ones are
    /// kept. A branch that did not fit is one to try another way and its errors
    /// describe a reading nobody wrote; a signposted failure names the author's
    /// own fault, and discarding what the attempt reported on the way to it
    /// hands them the next branch's "expected `)`" about a token they never
    /// typed.
    ///
    /// Usage: `match self.with_speculation(|p| p.try_parse_foo()) { … }` — the
    /// caller owes a decision per [`Speculation`] arm; a signposted refusal has
    /// no other branch to try and is reported rather than replaced.
    pub(crate) fn with_speculation<F, T>(&mut self, f: F) -> Speculation<T>
    where
        F: FnOnce(&mut Self) -> Result<T, ParseError>,
    {
        let saved_pos = self.pos;
        let saved_error_count = self.errors.len();
        let saved_splits = self.token_splits.len();

        match f(self) {
            Ok(result) => Speculation::Fit(result),
            Err(e) => {
                // Rollback: restore position, drop the attempt's errors (the
                // signposted ones excepted, see the doc) and undo any token
                // splits `expect_generic_close` applied (newest first), so a
                // rewritten `>>`/`>=` slot returns glued before the caller
                // re-parses.
                let verdict = if e.is_signposted() {
                    let kept: Vec<ParseError> = self
                        .errors
                        .drain(saved_error_count..)
                        .filter(ParseError::is_signposted)
                        .collect();
                    self.errors.extend(kept);
                    Speculation::Refused(e)
                } else {
                    self.errors.truncate(saved_error_count);
                    Speculation::NoFit
                };
                self.pos = saved_pos;
                while self.token_splits.len() > saved_splits {
                    if let Some((idx, orig)) = self.token_splits.pop() {
                        if idx < self.tokens.len() {
                            self.tokens[idx].token = orig;
                        }
                    }
                }
                verdict
            }
        }
    }
}

/// The outcome of a speculative parse — the decision the caller owes.
///
/// The three arms make explicit what a single `Err` conflated: a branch that
/// did not fit is one to try another way, while [`Refused`](Self::Refused)
/// names a fault in the author's own text and has no other branch to try.
/// Collapsing them let a caller fall through on a refusal and report the
/// fallback's "expected `;`" about a token nobody wrote — see the `for … of`
/// header, whose iterable is parsed before the shape is known.
#[derive(Debug)]
pub(crate) enum Speculation<T> {
    /// The attempt parsed; the caller commits to it.
    Fit(T),
    /// The attempt did not fit. The caller may try another shape: the cursor
    /// and the error accumulator are back where the attempt started.
    NoFit,
    /// The attempt refused the author's text by name
    /// ([`ParseError::is_signposted`]). The caller reports this error instead
    /// of falling back, whose diagnostic would blame another token.
    Refused(ParseError),
}
