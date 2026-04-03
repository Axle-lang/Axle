use crate::token::Token;
use logos::Logos;
use std::fmt;

/// Position in source code (byte offsets)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    /// Create a new span
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// Get span length in bytes
    pub fn len(&self) -> usize {
        self.end - self.start
    }

    /// Check if span is empty
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}..{}", self.start, self.end)
    }
}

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

/// Tokenize source code into a vector of spanned tokens
///
/// # Arguments
/// * `source` - Axle source code as string
///
/// # Returns
/// * `Ok(tokens)` - Vector of spanned tokens ending with EOF token
/// * `Err(errors)` - Vector of lexing errors encountered
///
/// # Example
/// ```ignore
/// let tokens = tokenize("var x = 42;")?;
/// assert_eq!(tokens[0].token, Token::Var);
/// ```
pub fn tokenize(source: &str) -> Result<Vec<SpannedToken>, Vec<LexError>> {
    let mut lexer = Token::lexer(source);
    let mut tokens = Vec::new();
    let mut errors = Vec::new();

    while let Some(result) = lexer.next() {
        let (start, end) = (lexer.span().start, lexer.span().end);
        let span = Span::new(start, end);

        match result {
            Ok(token) => {
                tokens.push(SpannedToken::new(token, span));
            }
            Err(_) => {
                let char_display = if start < end {
                    source[start..end].to_string()
                } else {
                    "EOF".to_string()
                };
                errors.push(LexError::new(
                    format!("Unexpected character: '{}'", char_display),
                    span,
                ));
            }
        }
    }

    // Add EOF token at end
    let eof_pos = source.len();
    tokens.push(SpannedToken::new(Token::Eof, Span::new(eof_pos, eof_pos)));

    if errors.is_empty() {
        Ok(tokens)
    } else {
        Err(errors)
    }
}

/// Convert byte offset to (line, column) position
///
/// # Arguments
/// * `source` - Source code
/// * `offset` - Byte offset
///
/// # Returns
/// * `(line, column)` - 1-indexed line and column numbers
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
}

#[test]
fn test_shared_data_identifier() {
    let tokens = tokenize("shared_data").expect("Should tokenize shared_data");
    println!("Tokens: {:?}", tokens);
    assert!(!tokens.is_empty());
}
