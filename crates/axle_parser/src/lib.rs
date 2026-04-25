//! Recursive descent parser for Axle language.
//!
//! Combines recursive descent for declarations/statements with
//! Pratt parsing (top-down operator precedence) for expressions.

pub(crate) mod declarations;
pub(crate) mod error;
pub(crate) mod expressions;
pub(crate) mod messages;
pub(crate) mod operator;
pub(crate) mod parser;
pub(crate) mod patterns;
pub(crate) mod statements;
pub(crate) mod types;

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
