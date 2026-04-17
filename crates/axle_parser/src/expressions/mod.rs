//! Expression parsing — Pratt parser entry and thematic atoms.
//!
//! The Pratt driver (`parse_expression` / `parse_expression_bp`) lives
//! here. Every thematic sub-parser lives in a sibling module:
//!
//! - [`infix`] — infix operators (binary, assignment, ternary, cast,
//!   type-check)
//! - [`prefix`] — `parse_prefix` dispatcher + atoms (literals, ident,
//!   unary, array, struct-init, async primitives)
//! - [`postfix`] — postfix (call, `.`, `?.`, `[]`, `++`/`--`) + call
//!   argument lists
//! - [`alloc`] — `new`, `malloc`
//! - [`lambda`] — paren/tuple/lambda disambiguation + lambda shapes
//! - [`strings`] — string literals and `"${…}"` interpolation
//! - [`match_expr`] — `match` as an expression

mod alloc;
mod infix;
mod lambda;
mod match_expr;
mod postfix;
mod prefix;
mod strings;

#[cfg(test)]
mod tests;

use crate::error::ParseError;
use crate::operator::{infix_binding_power, postfix_binding_power};
use crate::parser::Parser;
use axle_ast::Expression;

/// Binding power for unary prefix operators (`*`, `&`, `++`, `--`).
pub(super) const PREFIX_BINDING_POWER: u8 = 27;

impl Parser {
    /// Parse expression (entry point).
    pub fn parse_expression(&mut self) -> Result<Expression, ParseError> {
        self.parse_expression_bp(0)
    }

    /// Parse expression with binding power (Pratt parser — main loop).
    pub fn parse_expression_bp(&mut self, min_bp: u8) -> Result<Expression, ParseError> {
        let start = self.current_span();
        let mut left = self.parse_prefix()?;

        loop {
            let token = self.peek().clone();

            if let Some(bp) = postfix_binding_power(&token) {
                if bp < min_bp {
                    break;
                }
                left = self.parse_postfix(left)?;
                continue;
            }

            if let Some((l_bp, r_bp)) = infix_binding_power(&token) {
                if l_bp < min_bp {
                    break;
                }
                left = self.parse_infix(left, token, r_bp, start)?;
                continue;
            }

            break;
        }

        Ok(left)
    }
}
