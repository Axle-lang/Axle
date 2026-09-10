//! Formatter error type.
//!
//! A formatter must never rewrite source it cannot understand, so the
//! only way [`crate::format_source`] fails is a front-end failure: the
//! input did not lex or did not parse. Each is carried as the upstream
//! phase's own typed errors — no god-type, no `Box<dyn Error>` — so a
//! caller can render them through the same paths it already uses for the
//! lexer and parser.

use std::fmt::{self, Display, Formatter};

use axle_lexer::LexError;
use axle_parser::ParseError;

/// Why a format request could not be honoured. Both variants mean the
/// source is not well-formed; the formatter declines rather than emit a
/// mangled result.
#[derive(Debug, Clone)]
pub enum FmtError {
    /// The source failed to tokenize.
    Lex(LexError),
    /// The source tokenized but failed to parse.
    Parse(ParseError),
}

impl Display for FmtError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            FmtError::Lex(e) => write!(f, "{}", e),
            FmtError::Parse(e) => write!(f, "{}", e),
        }
    }
}

impl std::error::Error for FmtError {}

impl From<LexError> for FmtError {
    fn from(e: LexError) -> Self {
        FmtError::Lex(e)
    }
}

impl From<ParseError> for FmtError {
    fn from(e: ParseError) -> Self {
        FmtError::Parse(e)
    }
}
