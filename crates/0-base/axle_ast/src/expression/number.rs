//! Whether an expression is a number as written.
//!
//! Entry: an expression. Exit: `true` for a decimal, hex or float literal, or one
//! behind a minus sign. The formatter reads it to tell a table of numbers from a
//! list of operations.

use super::{Expression, ExpressionKind, UnaryOp};

impl Expression {
    /// `true` for a number as written: `7`, `0xFF`, `1.5`, or either behind a
    /// minus sign. A list of them is data, not a list of operations.
    pub fn is_number_literal(&self) -> bool {
        match &self.kind {
            ExpressionKind::IntLiteral(_) | ExpressionKind::FloatLiteral(_) => true,
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                operand,
            } => matches!(
                operand.kind,
                ExpressionKind::IntLiteral(_) | ExpressionKind::FloatLiteral(_)
            ),
            _ => false,
        }
    }
}
