//! Arithmetic / comparison / logical / bitwise / unary operator
//! diagnostics + division-by-zero gate.

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};
use axle_ast::Span;

impl SemanticError {
    def_error!(
        bitwise_non_integer(lhs: &str, rhs: &str) = E0001,
        "Bitwise operator requires integer operands, got {lhs} and {rhs}"
    );

    def_error!(
        arithmetic_non_numeric(lhs: &str, rhs: &str) = E0001,
        "Arithmetic operator requires numeric operands, got {lhs} and {rhs}"
    );

    def_error!(
        comparison_unordered(lhs: &str, rhs: &str) = E0001,
        "Comparison operator requires ordered operands, got {lhs} and {rhs}"
    );

    def_error!(
        equality_incompatible(lhs: &str, rhs: &str) = E0001,
        "Equality operator operands must be compatible, got {lhs} and {rhs}"
    );

    def_error!(
        logic_non_bool(side: &str, found: &str) = E0001,
        "Logical operator expects a boolean on the {side}, got {found}"
    );

    def_error!(
        unary_invalid_operand(op: &str, found: &str) = E0001,
        "Unary `{op}` cannot be applied to operand of type {found}"
    );

    def_error!(
        inc_dec_non_numeric(found: &str) = E0001,
        "Increment / decrement (`++` / `--`) requires a numeric operand, got {found}"
    );

    /// Right-hand side of `/` or `%` is a literal `0` / `0.0` —
    /// catch the SIGFPE before it reaches LLVM.
    pub fn division_by_zero(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0019,
            "Division or modulo by zero",
            span,
            "Replace the literal `0` divisor, or guard the operation with an `if`.",
        )
    }
}
