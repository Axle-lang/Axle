use crate::token::Token;
use axle_common::Span;
use logos::Logos;
use std::fmt;

/// Token with its position in source code
#[derive(Debug, Clone, PartialEq)]
pub struct SpannedToken {
    pub token: Token,
    pub span: Span,
}

impl SpannedToken {
    /// Create a new spanned token
    pub fn new(token: Token, span: Span) -> Self {
        Self { token, span }
    }
}

impl fmt::Display for SpannedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} @ {}", self.token, self.span)
    }
}

/// Lexer error with location info
#[derive(Debug, Clone, PartialEq)]
pub struct LexError {
    pub message: String,
    pub span: Span,
}

impl LexError {
    /// Create a new lex error
    pub fn new(message: String, span: Span) -> Self {
        Self { message, span }
    }
}

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} @ {}", self.message, self.span)
    }
}

impl std::error::Error for LexError {}

/// Type-safe conversion from usize (logos span positions) to u32 (AST span positions).
/// Saturates to u32::MAX if the position exceeds 2^32 bytes (practical limit for source files).
fn saturate_usize_to_u32(pos: usize) -> u32 {
    u32::try_from(pos).unwrap_or(u32::MAX)
}

/// Tokenize source code into a vector of spanned tokens.
///
/// Lexes the entire source and collects all tokens into a vector,
/// ending with an EOF token. If any lexing errors are encountered
/// (invalid characters), they are collected and returned as an error.
///
/// # Arguments
/// * `source` - Axle source code as a string slice
///
/// # Returns
/// * `Ok(tokens)` - Vector of spanned tokens ending with EOF token
/// * `Err(errors)` - Non-empty vector of lexing errors encountered
///
/// # Example
/// ```ignore
/// let tokens = tokenize("const x = 42;")?;
/// assert_eq!(tokens[0].token, Token::Const);
/// assert_eq!(tokens.last().unwrap().token, Token::Eof);
/// ```
pub fn tokenize(source: &str) -> Result<Vec<SpannedToken>, Vec<LexError>> {
    tokenize_with_source(source, axle_common::SourceId::ANONYMOUS)
}

/// Tokenize `source`, tagging every emitted span with `source_id`.
///
/// Preferred entry point for callers that have a `SourceMap` and
/// want diagnostics to resolve back to the right file (audit §4).
/// `tokenize()` is a thin wrapper calling this with
/// [`SourceId::ANONYMOUS`].
pub fn tokenize_with_source(
    source: &str,
    source_id: axle_common::SourceId,
) -> Result<Vec<SpannedToken>, Vec<LexError>> {
    let mut lexer = Token::lexer(source);
    let mut tokens = Vec::new();
    let mut errors = Vec::new();

    while let Some(result) = lexer.next() {
        let lexer_span = lexer.span();
        let start = saturate_usize_to_u32(lexer_span.start);
        let end = saturate_usize_to_u32(lexer_span.end);
        let span = Span::with_source(source_id, start, end);

        match result {
            Ok(token) => {
                tokens.push(SpannedToken::new(token, span));
            }
            Err(_) => {
                let char_display = format_error_char(source, start, end);
                errors.push(LexError::new(
                    format!("Unexpected character: '{}'", char_display),
                    span,
                ));
            }
        }
    }

    // Add EOF token at end.
    let eof_pos = saturate_usize_to_u32(source.len());
    tokens.push(SpannedToken::new(
        Token::Eof,
        Span::with_source(source_id, eof_pos, eof_pos),
    ));

    if errors.is_empty() {
        Ok(tokens)
    } else {
        Err(errors)
    }
}

/// Convert byte offset to (line, column) position.
///
/// Walks through the source code, counting newlines to find the line number
/// and counting characters to find the column number (1-indexed).
///
/// # Arguments
/// * `source` - Source code
/// * `offset` - Byte offset in the source
///
/// # Returns
/// * `(line, column)` - 1-indexed line and column numbers
///
/// # Example
/// ```
/// # use axle_lexer::offset_to_line_col;
/// let source = "hello\nworld";
/// assert_eq!(offset_to_line_col(source, 0), (1, 1));
/// assert_eq!(offset_to_line_col(source, 6), (2, 1));
/// ```
pub fn offset_to_line_col(source: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col = 1;

    for (i, c) in source.char_indices() {
        if i == offset {
            break;
        }
        if c == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }

    (line, col)
}

/// Format a character span for error messages.
/// Returns the substring, or "EOF" if at end of file.
fn format_error_char(source: &str, start: u32, end: u32) -> String {
    let start_usize = start as usize;
    let end_usize = end as usize;
    if start < end && end_usize <= source.len() {
        source[start_usize..end_usize].to_string()
    } else {
        "EOF".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_span_creation() {
        let span = Span::new(0, 5);
        assert_eq!(span.len(), 5);
        assert!(!span.is_empty());
    }

    #[test]
    fn test_empty_span() {
        let span = Span::new(5, 5);
        assert!(span.is_empty());
    }

    #[test]
    fn test_offset_to_line_col() {
        let source = "hello\nworld";
        assert_eq!(offset_to_line_col(source, 0), (1, 1));
        assert_eq!(offset_to_line_col(source, 6), (2, 1));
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
    fn test_error_on_invalid_char() {
        let result = tokenize("const x $ 42");
        assert!(result.is_err());
    }

    #[test]
    fn test_shared_data_identifier() {
        let tokens = tokenize("shared_data").expect("Should tokenize shared_data");
        println!("Tokens: {:?}", tokens);
        assert!(!tokens.is_empty());
    }
}
