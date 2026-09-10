use std::fmt;

use logos::Logos;

use axle_diagnostics::Span;

use crate::error::LexError;
use crate::token::Token;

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
    tokenize_with_source(source, axle_diagnostics::SourceId::ANONYMOUS)
}

/// Tokenize `source`, tagging every emitted span with `source_id`.
///
/// Preferred entry point for callers that have a `SourceMap` and
/// want diagnostics to resolve back to the right file.
/// `tokenize()` is a thin wrapper calling this with
/// [`SourceId::ANONYMOUS`].
pub fn tokenize_with_source(
    source: &str,
    source_id: axle_diagnostics::SourceId,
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
/// Unlike [`tokenize_with_source`], an invalid character never discards
/// the valid tokens lexed around it: the IDE recovery path needs the
/// surviving token stream to keep parsing, hovering and completing while
/// the buffer is mid-edit. The terminating EOF token and the `!is`
/// fixup are applied just as on the batch path, so the recovered stream
/// is structurally identical to a clean lex minus the rejected spans.
pub fn tokenize_recovering(
    source: &str,
    source_id: axle_diagnostics::SourceId,
) -> (Vec<SpannedToken>, Vec<LexError>) {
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
                // A rejected token that begins with a digit is a numeric
                // literal the callback could not fit into its target type
                // (overflow) — report it instead of letting it lex to 0.
                let slice = &source[lexer_span.start..lexer_span.end];
                let message = if slice.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                    crate::error::msg::number_literal_out_of_range(slice)
                } else {
                    crate::error::msg::unexpected_character(&format_error_char(source, start, end))
                };
                errors.push(LexError::new(message, span));
            }
        }
    }

    // Add EOF token at end.
    let eof_pos = saturate_usize_to_u32(source.len());
    tokens.push(SpannedToken::new(
        Token::Eof,
        Span::with_source(source_id, eof_pos, eof_pos),
    ));

    fixup_notis_glued_to_identifier(&mut tokens, source);

    (tokens, errors)
}

/// Logos's longest-match rule turns `!is_prime` into `[NotIs, Identifier("_prime")]`
/// because it commits to the 3-char `!is` token before the parser can see that the
/// next character continues an identifier. Logos has no look-around assertions to
/// express the boundary inline, so we patch the stream after the fact: any `NotIs`
/// whose end byte sits flush against a `[A-Za-z0-9_]` is rewritten into a `Not`
/// token plus a stitched identifier whose name re-includes the `is` characters.
fn fixup_notis_glued_to_identifier(tokens: &mut Vec<SpannedToken>, source: &str) {
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].token != Token::NotIs {
            i += 1;
            continue;
        }
        let notis_end = tokens[i].span.end() as usize;
        let glued = bytes
            .get(notis_end)
            .is_some_and(|&b| b == b'_' || b.is_ascii_alphanumeric());
        if !glued {
            i += 1;
            continue;
        }
        let notis_start = tokens[i].span.start();
        let bang_span = Span::with_source(tokens[i].span.source(), notis_start, notis_start + 1);
        // The next token (if any) is the identifier logos lexed starting just
        // after `!is`. Re-stitch it with the leading "is" so the source surface
        // round-trips.
        let next = tokens.get(i + 1).cloned();
        match next {
            Some(SpannedToken {
                token: Token::Identifier(name),
                span: ident_span,
            }) if ident_span.start() as usize == notis_end => {
                let stitched_name = format!("is{}", name);
                let stitched_span =
                    Span::with_source(ident_span.source(), notis_start + 1, ident_span.end());
                tokens[i] = SpannedToken::new(Token::Not, bang_span);
                tokens[i + 1] = SpannedToken::new(Token::Identifier(stitched_name), stitched_span);
                i += 2;
            }
            _ => {
                // No identifier glued to `!is` — nothing to merge with. Still
                // demote to `Not` because the source clearly did not intend
                // the type-check operator (something like `!is42` or
                // `!is.foo`). The downstream `is` literal is recovered by
                // re-injecting an `Is` token at the right span.
                let is_span = Span::with_source(
                    tokens[i].span.source(),
                    notis_start + 1,
                    tokens[i].span.end(),
                );
                tokens[i] = SpannedToken::new(Token::Not, bang_span);
                tokens.insert(i + 1, SpannedToken::new(Token::Is, is_span));
                i += 2;
            }
        }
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
    fn test_kw_constants_lex_as_keywords_not_identifiers() {
        use crate::token::kw;
        let all = [
            kw::LET,
            kw::CONST,
            kw::USE,
            kw::NEW,
            kw::SELF,
            kw::SUPER,
            kw::PTR,
            kw::SHARED,
            kw::VOLATILE,
            kw::UNSAFE,
            kw::READONLY,
        ];
        for s in all {
            let tokens = tokenize(s).expect("kw constant must lex");
            assert!(
                !matches!(tokens[0].token, Token::Identifier(_)),
                "kw `{s}` must mirror a logos keyword rule, not lex as an identifier"
            );
        }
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
        assert_eq!(tokens[0].token, Token::DocComment(String::new()));
    }

    #[test]
    fn test_shared_data_identifier() {
        let tokens = tokenize("shared_data").expect("Should tokenize shared_data");
        println!("Tokens: {:?}", tokens);
        assert!(!tokens.is_empty());
    }

    #[test]
    fn notis_is_left_alone_when_followed_by_a_separator() {
        // `value !is Type` is the legitimate negative-type-check
        // operator and must keep emitting `NotIs`.
        let tokens = tokenize("x !is i32").expect("lex");
        let kinds: Vec<&Token> = tokens.iter().map(|t| &t.token).collect();
        assert_eq!(kinds[0], &Token::Identifier("x".into()));
        assert_eq!(kinds[1], &Token::NotIs);
        assert_eq!(kinds[2], &Token::TypeI32);
    }

    #[test]
    fn notis_is_split_when_followed_by_an_identifier_continuation() {
        // `!is_prime(n)` was being eaten as `NotIs` + `_prime`; the
        // post-processor must rewrite that to `Not` + `is_prime`.
        let tokens = tokenize("!is_prime(n)").expect("lex");
        let kinds: Vec<&Token> = tokens.iter().map(|t| &t.token).collect();
        assert_eq!(kinds[0], &Token::Not);
        assert_eq!(kinds[1], &Token::Identifier("is_prime".into()));
        assert_eq!(kinds[2], &Token::LParen);
        assert_eq!(kinds[3], &Token::Identifier("n".into()));
        assert_eq!(kinds[4], &Token::RParen);
    }

    #[test]
    fn notis_split_preserves_source_spans() {
        // The stitched identifier must cover the full `is_prime` range
        // in the original source so diagnostics point at the right
        // text. Sanity-check both spans line up with the raw bytes.
        let source = "!is_prime";
        let tokens = tokenize(source).expect("lex");
        assert_eq!(tokens[0].token, Token::Not);
        assert_eq!(tokens[0].span.start(), 0);
        assert_eq!(tokens[0].span.end(), 1);
        assert_eq!(tokens[1].token, Token::Identifier("is_prime".into()));
        assert_eq!(tokens[1].span.start(), 1);
        assert_eq!(tokens[1].span.end(), source.len() as u32);
    }
}
