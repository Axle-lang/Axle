//! Parser for Axle language.
//!
//! Parses a stream of tokens into an Abstract Syntax Tree.

use axle_ast::Program;
use axle_lexer::Token;

/// Parser for converting tokens into AST.
#[allow(dead_code)]
pub struct Parser {
    tokens: Vec<Token>,
    position: usize,
}

impl Parser {
    /// Create a new parser for the given tokens.
    pub fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            position: 0,
        }
    }

    /// Parse tokens into a program.
    pub fn parse(&mut self) -> Result<Program, String> {
        Ok(Program {
            declarations: vec![],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parser_creation() {
        let parser = Parser::new(vec![]);
        assert_eq!(parser.position, 0);
    }
}
