//! Why a token rule turned down what it matched.
//!
//! A rule knows the reason and the bytes at fault; the driver knows the source
//! and the file. The first hands a [`Refusal`] to the second, which makes the
//! [`LexError`](crate::LexError) of it.

use std::ops::Range;

use logos::Lexer;

use crate::error::msg;
use crate::token::Token;

/// One refused token.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Refusal {
    pub reason: Reason,
    /// The bytes at fault, when they are not the whole token.
    pub at: Option<Range<usize>>,
}

/// What is wrong with a refused token.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Reason {
    /// No rule starts with these bytes. The answer of the lexer itself, when no
    /// rule spoke.
    #[default]
    UnexpectedCharacter,
    /// A number no type can hold.
    NumberOutOfRange,
    /// Digits with letters stuck to them.
    NumberRunIntoLetters,
    /// A `"` or a `'` with no closing one on its line.
    UnclosedQuote,
    /// A backtick with no closing one.
    UnclosedTemplate,
    /// A `/*` with no `*/`.
    UnclosedComment,
    /// `''`.
    EmptyChar,
    /// `'ab'`.
    SeveralCharacters,
    /// A backslash before a character it means nothing with.
    UnknownEscape,
    /// A `\u` that names no character.
    MalformedUnicodeEscape,
    /// A `${` with no `}` in its string.
    UnclosedHole,
}

impl Refusal {
    /// A refusal of the bytes `at`, inside the token.
    pub fn at(reason: Reason, at: Range<usize>) -> Self {
        Self {
            reason,
            at: Some(at),
        }
    }

    /// A refusal of what `lexer` just matched, an opener nothing closes. It
    /// takes the rest of the source with it: that is what the opener encloses.
    pub fn of_an_opener(lexer: &mut Lexer<Token>, reason: Reason) -> Self {
        let opener = lexer.span();
        lexer.bump(lexer.remainder().len());
        Self::at(reason, opener)
    }

    /// The same refusal, `bytes` further into the source.
    pub fn moved_by(self, bytes: usize) -> Self {
        let at = self.at.map(|at| at.start + bytes..at.end + bytes);
        Self { at, ..self }
    }
}

impl From<Reason> for Refusal {
    fn from(reason: Reason) -> Self {
        Self { reason, at: None }
    }
}

impl Reason {
    /// What to say of `refused`, the bytes at fault.
    pub fn message(self, refused: &str) -> String {
        match self {
            Self::UnexpectedCharacter => msg::unexpected_character(refused),
            Self::NumberOutOfRange => msg::number_out_of_range(refused),
            Self::NumberRunIntoLetters => msg::number_run_into_letters(refused),
            Self::UnclosedQuote => msg::unclosed_quote(refused),
            Self::UnclosedTemplate => msg::UNCLOSED_TEMPLATE.to_string(),
            Self::UnclosedComment => msg::UNCLOSED_COMMENT.to_string(),
            Self::EmptyChar => msg::EMPTY_CHAR.to_string(),
            Self::SeveralCharacters => msg::several_characters(refused),
            Self::UnknownEscape => msg::unknown_escape(refused),
            Self::MalformedUnicodeEscape => msg::malformed_unicode_escape(refused),
            Self::UnclosedHole => msg::UNCLOSED_HOLE.to_string(),
        }
    }
}

/// A block comment nothing closes.
pub fn unclosed_comment(lexer: &mut Lexer<Token>) -> Result<(), Refusal> {
    Err(Refusal::of_an_opener(lexer, Reason::UnclosedComment))
}
