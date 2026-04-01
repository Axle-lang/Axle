//! Lexer for Axle language.
//!
//! Tokenizes Axle source code using logos-based lexing.

/// Token types for Axle language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    // Keywords
    Function,
    Struct,
    If,
    Else,
    While,
    Return,
    Var,
    Immut,
    
    // Literals
    Integer(i64),
    Float(String),
    String(String),
    Identifier(String),
    
    // Operators
    Plus,
    Minus,
    Star,
    Slash,
    Equal,
    EqualEqual,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    
    // Delimiters
    LeftParen,
    RightParen,
    LeftBrace,
    RightBrace,
    LeftBracket,
    RightBracket,
    Comma,
    Colon,
    Semicolon,
    Arrow,
    
    // Special
    Eof,
}

/// Lexer for tokenizing Axle source code.
pub struct Lexer {
    input: String,
    position: usize,
}

impl Lexer {
    /// Create a new lexer for the given input.
    pub fn new(input: &str) -> Self {
        Self {
            input: input.to_string(),
            position: 0,
        }
    }
    
    /// Lex the entire input into tokens.
    pub fn lex(&mut self) -> Result<Vec<Token>, String> {
        Ok(vec![])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test]
    fn test_lexer_creation() {
        let lexer = Lexer::new("function main() { }");
        assert_eq!(lexer.position, 0);
    }
}
