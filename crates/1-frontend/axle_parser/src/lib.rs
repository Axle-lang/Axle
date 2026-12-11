//! Layer: L2 — Front-end — pure functions over the L1 structures.
//! Depends on: axle_lexer (L2), axle_ast (L1), axle_common (L0).
//!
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

use axle_ast::program::Program;
use axle_ast::Span;

use axle_lexer::SpannedToken;

/// Main parsing entry point
/// Input: tokens from lexer
/// Output: Program or list of parse errors
pub fn parse(tokens: Vec<SpannedToken>) -> Result<Program, Vec<ParseError>> {
    let (program, errors) = parse_recovering(tokens);
    if errors.is_empty() {
        Ok(program)
    } else {
        Err(errors)
    }
}

/// Recovering parse entry point: returns the recovered [`Program`]
/// **and** every accumulated [`ParseError`], unconditionally.
///
/// `parse_program` already synchronises past a bad declaration and keeps
/// going, so a single syntax error never blanks the rest of the tree.
/// The IDE path consumes that partial AST to keep hover / completion /
/// goto working mid-edit; the errors travel alongside it for diagnostics
/// rather than replacing the result.
pub fn parse_recovering(tokens: Vec<SpannedToken>) -> (Program, Vec<ParseError>) {
    let mut parser = Parser::new(tokens);
    match parser.parse_program() {
        Ok(program) => {
            let errors = parser.take_errors();
            (program, errors)
        }
        Err(e) => {
            let mut errors = parser.take_errors();
            errors.push(e);
            (Program::new(Vec::new(), Span::new(0, 0)), errors)
        }
    }
}
