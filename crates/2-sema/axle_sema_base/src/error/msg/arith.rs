//! Arithmetic / comparison / logical / bitwise / unary operator
//! diagnostics + division-by-zero gate.

use axle_diagnostics::Span;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

impl SemanticError {
    def_error!(
        arith_compound_non_numeric(target: &str) = E0001,
        "a compound arithmetic assignment needs a number, and the target is `{target}`",
        hint = "`x += y` updates a number or a SIMD vector in place, and `+=` appends to \
                a `string`. Write the operation out for any other type."
    );

    def_error!(
        bitwise_non_integer(lhs: &str, rhs: &str) = E0001,
        "Bitwise operator requires integer operands, got {lhs} and {rhs}"
    );

    def_error!(
        vector_bitwise_shape_mismatch(lhs: &str, rhs: &str) = E0001,
        "Bitwise operator on vectors requires two integer-lane vectors of the same shape, \
         got {lhs} and {rhs}",
        hint = "A vector operand is never broadcast or reinterpreted: both sides need the \
                same lane type, signedness and lane count. Lift a scalar with `.splat(…)`; \
                only a shift count may stay a scalar."
    );

    def_error!(
        vector_shift_count_type(vector: &str, lane: &str, found: &str) = E0001,
        "Shift count for {vector} must be a {vector} or a {lane}, got {found}",
        hint = "A scalar count is applied to every lane, so it takes the lane's own type: \
                write `… as {lane}`."
    );

    def_error!(
        arithmetic_non_numeric(lhs: &str, rhs: &str) = E0001,
        "Arithmetic operator requires numeric operands, got {lhs} and {rhs}"
    );

    def_error!(
        signed_unsigned_mix(signed_ty: &str, unsigned_ty: &str) = E0037,
        "cannot mix `{signed_ty}` and `{unsigned_ty}` in one operation: \
         one is signed, the other is not",
        hint = "Convert one side explicitly — `… as {unsigned_ty}` or \
                `… as {signed_ty}`. Axle will not convert for you here: the \
                same bits read as `-1` when signed and as the largest \
                possible value when unsigned, so an implicit conversion \
                would silently change what this operation means."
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
        identity_on_value(ty: &str) = E0772,
        "`===` compares identity, and `{ty}` is a value: there is no \"same one\" to ask",
        hint = "Use `==` (or `!=`) to compare what the two values hold. `===` and \
                `!==` are for objects, arrays, `Shared<T>`, `Weak<T>` and trait \
                objects, where two names may be the same instance."
    );

    def_error!(
        logical_compound_target_impure() = E0001,
        "the target of `&&=` / `||=` / `??=`, or of `+=` on a `string`, must be a plain \
         variable or field chain",
        hint = "An index or call in the target would be evaluated twice \
                (once for the read, once for the write). Store the receiver \
                in a local first, then assign through the local."
    );

    def_error!(
        logic_non_bool(side: &str, found: &str) = E0001,
        "Logical operator expects a bool on the {side}, got {found}"
    );

    def_error!(
        negate_unsigned(ty: &str) = E0038,
        "`-` has no meaning on `{ty}`: an unsigned integer has no negative values",
        hint = "Declare the value with a signed type (`i32`, `i64`, …) if it \
                can be negative; write `~x` for the bitwise complement; write \
                `0 - x` for a subtraction from zero, which wraps like every \
                other Axle integer operation."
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
        shift_count_too_wide(count: i128, width: u32, ty: &str) = E0001,
        "Shift count {count} is out of range for type {ty} (must be 0..{width})"
    );

    /// Right-hand side of integer `/` or `%` is a literal `0` — catch it at
    /// compile time, since integer division by zero traps. A non-literal
    /// divisor that turns out to be zero traps at run time through the guard in
    /// `axle_codegen::hir_codegen::ops::div_guard`. Float `/` and `%` follow
    /// IEEE-754 and never raise this.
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
