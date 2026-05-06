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

    def_error!(
        shift_count_too_wide(count: i64, width: u32, ty: &str) = E0001,
        "Shift count {count} is out of range for type {ty} (must be 0..{width})"
    );

    /// Right-hand side of `/` or `%` is a literal integer `0` —
    /// catch the SIGFPE before it reaches LLVM. Floats `0.0` are
    /// handled differently and **not** rejected here: per IEEE 754,
    /// `f / 0.0` produces `±Inf` (signed by the dividend) and
    /// `0.0 / 0.0` produces `NaN` — both are well-defined values
    /// the language deliberately propagates rather than trapping.
    /// See `axle_codegen::hir_codegen::ops` for the LLVM `fdiv`
    /// emission that preserves the IEEE semantics.
    pub fn division_by_zero(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0019,
            "Division or modulo by zero",
            span,
            "Replace the literal `0` divisor, or guard the operation with an `if`.",
        )
    }

    /// Literal `INT_MIN / -1` or `INT_MIN % -1` — the mathematical
    /// quotient (`-INT_MIN == INT_MAX + 1`) doesn't fit, and LLVM
    /// `sdiv` / `srem` produce poison values for this pair. Catch
    /// at sema so a typo `i32::MIN / -1` doesn't silently emit UB.
    pub fn division_overflow(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            "Division or modulo of INT_MIN by -1 overflows the integer range \
             (LLVM produces a poison value)",
            span,
            "Replace one of the literal operands, or widen the dividend before the operation.",
        )
    }
}
