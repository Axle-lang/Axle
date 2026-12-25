//! The driver: runs the token rules over a source, places every token in the
//! file and turns every refusal into an error.
//!
//! Entry: any text, however broken. Exit: the tokens in source order, ended by
//! one [`Token::Eof`], and the errors beside them. Every span slices the source.

use std::fmt;
use std::ops::Range;

use logos::{Lexer, Logos};

use axle_diagnostics::{SourceId, Span};

use crate::error::LexError;
use crate::keywords::continues_name;
use crate::token::Token;
use crate::trivia::{Comments, Lexed};

/// A token and where it is written.
#[derive(Debug, Clone, PartialEq)]
pub struct SpannedToken {
    pub token: Token,
    pub span: Span,
}

impl fmt::Display for SpannedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} @ {}", self.token, self.span)
    }
}

/// A byte offset as a span holds it. In a source longer than a span can address,
/// everything past the last offset is placed there.
pub(crate) fn span_offset(byte: usize) -> u32 {
    u32::try_from(byte).unwrap_or(u32::MAX)
}

/// Tokenize `source`, whose spans belong to no file.
///
/// # Errors
///
/// Every refusal, in source order; never an empty list.
///
/// # Example
///
/// ```
/// use axle_lexer::{tokenize, Token};
///
/// let tokens = tokenize("const x = 42;").expect("this lexes");
/// assert_eq!(tokens[0].token, Token::Const);
/// assert_eq!(tokens.last().map(|t| &t.token), Some(&Token::Eof));
/// assert!(tokenize("const x = #;").is_err());
/// ```
pub fn tokenize(source: &str) -> Result<Vec<SpannedToken>, Vec<LexError>> {
    tokenize_with_source(source, SourceId::ANONYMOUS)
}

/// Tokenize `source`, tagging every span with `source_id`, so a caller that has
/// a `SourceMap` resolves a diagnostic back to the right file.
///
/// # Errors
///
/// Every refusal, in source order; never an empty list.
pub fn tokenize_with_source(
    source: &str,
    source_id: SourceId,
) -> Result<Vec<SpannedToken>, Vec<LexError>> {
    let (tokens, errors) = tokenize_recovering(source, source_id);
    if errors.is_empty() {
        Ok(tokens)
    } else {
        Err(errors)
    }
}

/// Tokenize `source` into the full token stream **and** every lexing
/// error, returning both unconditionally.
///
/// Unlike [`tokenize_with_source`], a refusal never discards the valid tokens
/// around it: the IDE needs the surviving stream to keep parsing, hovering and
/// completing while the buffer is mid-edit. The stream is what a clean source
/// gives, less the refused bytes, and it ends in [`Token::Eof`] all the same.
pub fn tokenize_recovering(
    source: &str,
    source_id: SourceId,
) -> (Vec<SpannedToken>, Vec<LexError>) {
    let (lexed, errors) = lex(source, source_id);
    (lexed.tokens, errors)
}

/// The one reading of a source: its tokens, its comments and its errors.
pub(crate) fn lex(source: &str, source_id: SourceId) -> (Lexed, Vec<LexError>) {
    let span_of = |start: usize, end: usize| {
        Span::with_source(source_id, span_offset(start), span_offset(end))
    };
    let comments = Comments::none_in(source_id);
    let mut lexer = lexer_at(source, first_byte_of_text(source), comments);
    let mut tokens = Vec::with_capacity(source.len() / BYTES_PER_TOKEN);
    let mut errors = Vec::new();

    while let Some(result) = lexer.next() {
        let Range { start, end } = lexer.span();
        match result {
            Ok(Token::NotIs) if goes_on_as_a_name(lexer.remainder()) => {
                let name = start + NEGATION.len();
                tokens.push(SpannedToken {
                    token: Token::Not,
                    span: span_of(start, name),
                });
                lexer = lexer_at(source, name, lexer.extras);
            }
            Ok(token) => tokens.push(SpannedToken {
                token,
                span: span_of(start, end),
            }),
            Err(refusal) => {
                let at = refusal.at.unwrap_or(start..end);
                let message = refusal.reason.message(&source[at.clone()]);
                errors.push(LexError::new(message, span_of(at.start, at.end)));
            }
        }
    }

    tokens.push(SpannedToken {
        token: Token::Eof,
        span: span_of(source.len(), source.len()),
    });
    let comments = lexer.extras.into_spans();
    (Lexed { tokens, comments }, errors)
}

/// How many bytes of source one token takes, white space and comments included,
/// in dense code: the room to make for the tokens before reading them.
const BYTES_PER_TOKEN: usize = 8;

/// What stands before the name in `!isnew`.
const NEGATION: &str = "!";

/// The mark some editors write at the start of a file to say it is UTF-8. It is
/// not part of the program.
const BYTE_ORDER_MARK: char = '\u{feff}';

/// Where the program starts in `source`: after the byte order mark, if any.
fn first_byte_of_text(source: &str) -> usize {
    match source.starts_with(BYTE_ORDER_MARK) {
        true => BYTE_ORDER_MARK.len_utf8(),
        false => 0,
    }
}

/// A lexer that reads `source` from byte `start`, and counts from the start of
/// the source. `comments` are the ones met before.
fn lexer_at(source: &str, start: usize, comments: Comments) -> Lexer<'_, Token> {
    let mut lexer = Token::lexer_with_extras(source, comments);
    lexer.bump(start);
    lexer
}

/// Whether `rest`, what follows a matched `!is`, continues a name.
///
/// The longest match takes the operator out of `!isnew`, and a token rule cannot
/// look at the byte after it. The driver does: there the `!` stands alone, and
/// the reading starts again at the name, which may well be spelled with a
/// keyword (`isnew`) or a digit (`is3D`).
fn goes_on_as_a_name(rest: &str) -> bool {
    rest.bytes().next().is_some_and(continues_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tokenize_steps_over_a_byte_order_mark_at_the_start() {
        let tokens = tokenize("\u{feff}fn main").expect("the mark is not part of the program");
        assert_eq!(tokens[0].token, Token::Fn);
        assert_eq!(tokens[0].span.start() as usize, BYTE_ORDER_MARK.len_utf8());
        assert!(tokenize("fn \u{feff}main").is_err(), "only at the start");
    }

    #[test]
    fn test_tokenize_empty() {
        let tokens = tokenize("").unwrap();
        assert_eq!(tokens.len(), 1); // Only EOF
        assert_eq!(tokens[0].token, Token::Eof);
    }

    #[test]
    fn test_tokenize_single_keyword() {
        let tokens = tokenize("const").unwrap();
        assert_eq!(tokens[0].token, Token::Const);
        assert_eq!(tokens[1].token, Token::Eof);
    }

    #[test]
    fn test_tokenize_ignores_comments() {
        let tokens = tokenize("const x // comment\nconst y").unwrap();
        // Should skip comment and parse both consts
        let has_two_consts = tokens.iter().filter(|t| t.token == Token::Const).count() == 2;
        assert!(has_two_consts);
    }

    #[test]
    fn test_tokenize_block_comment() {
        let tokens = tokenize("const /* skip */ x").unwrap();
        assert_eq!(tokens[0].token, Token::Const);
        assert_eq!(tokens[1].token, Token::Identifier("x".to_string()));
    }

    #[test]
    fn test_tokenize_block_comment_multiline() {
        // Leading `/**`, per-line ` * `, `**/`
        // closer and an empty `/**/` must all be skipped cleanly.
        let src = "const /**/ a /**\n * doc line\n * more\n **/ b /** inline **/ c";
        let tokens = tokenize(src).unwrap();
        assert_eq!(tokens[0].token, Token::Const);
        assert_eq!(tokens[1].token, Token::Identifier("a".to_string()));
        assert_eq!(tokens[2].token, Token::Identifier("b".to_string()));
        assert_eq!(tokens[3].token, Token::Identifier("c".to_string()));
    }

    #[test]
    fn test_error_on_invalid_char() {
        let result = tokenize("const x $ 42");
        assert!(result.is_err());
    }

    #[test]
    fn test_tokenize_empty_doc_comment_yields_empty_string() {
        // A bare `///` with no trailing text must lex to an empty
        // doc-comment payload, never panic on the prefix slice.
        let tokens = tokenize("///").expect("lex empty doc comment");
        assert_eq!(tokens[0].token, Token::DocComment("".into()));
    }
}
