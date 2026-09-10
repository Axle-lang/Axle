//! Lexer error type and its message factories.
//!
//! [`LexError`] is the diagnostic every lexer failure returns. Its message
//! strings are built by the [`msg`] factories so the wording lives in one
//! canonical place — the same rule sema (`SemanticError::*`) and codegen
//! (`error::msg::*`) follow. No lexer site spells an error string inline.

use std::fmt;

use axle_diagnostics::Span;

/// Lexer error with location info.
#[derive(Debug, Clone, PartialEq)]
pub struct LexError {
    pub message: String,
    pub span: Span,
    /// Additional labeled spans rendered alongside `span`. Empty for
    /// single-span diagnostics.
    pub labels: Vec<(Span, String)>,
}

impl LexError {
    /// Create a new lex error.
    pub fn new(message: String, span: Span) -> Self {
        Self {
            message,
            span,
            labels: Vec::new(),
        }
    }

    /// Attach a secondary labeled span.
    pub fn with_label(mut self, span: Span, label: impl Into<String>) -> Self {
        self.labels.push((span, label.into()));
        self
    }
}

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} @ {}", self.message, self.span)
    }
}

impl std::error::Error for LexError {}

/// Message factories for [`LexError`]. Every user-facing lexer string is
/// built here so renaming a wording is a single edit and grep stays useful.
pub(crate) mod msg {
    /// A numeric literal whose value does not fit its widest target type
    /// (an integer past `i64`, or a float that overflows to `±inf`).
    pub(crate) fn number_literal_out_of_range(slice: &str) -> String {
        format!("number literal `{}` is out of range", slice)
    }

    /// A byte the lexer could not start any token from.
    pub(crate) fn unexpected_character(display: &str) -> String {
        format!("Unexpected character: '{}'", display)
    }
}
