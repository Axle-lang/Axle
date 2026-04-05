//! Recursive descent parser for Axle language.
//!
//! Combines recursive descent for declarations/statements with
//! Pratt parsing (top-down operator precedence) for expressions.

pub mod declarations;
pub mod error;
pub mod expressions;
pub mod operator;
pub mod parser;
pub mod statements;
pub mod types;

pub use error::ParseError;
pub use parser::Parser;

use axle_ast::Program;
use axle_lexer::SpannedToken;

/// Main parsing entry point
/// Input: tokens from lexer
/// Output: Program or list of parse errors
pub fn parse(tokens: Vec<SpannedToken>) -> Result<Program, Vec<ParseError>> {
    let mut parser = Parser::new(tokens);
    match parser.parse_program() {
        Ok(program) => {
            let errors = parser.take_errors();
            if errors.is_empty() {
                Ok(program)
            } else {
                Err(errors)
            }
        }
        Err(e) => {
            let mut errors = parser.take_errors();
            errors.push(e);
            Err(errors)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_empty_program() {
        let tokens = vec![];
        let result = parse(tokens);
        match result {
            Ok(program) => {
                assert_eq!(program.declarations.len(), 0);
            }
            Err(_) => panic!("Failed to parse empty program"),
        }
    }
}
