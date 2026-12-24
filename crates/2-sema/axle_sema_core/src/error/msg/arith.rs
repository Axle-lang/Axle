//! Arithmetic / comparison / logical / bitwise / unary operator
//! diagnostics + division-by-zero gate.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

impl SemanticError {
    def_error!(
        arith_compound_non_numeric(target: &str) = E0001,
        "This operator updates a number in place, but the target is `{target}`",
        hint = "`x += y` updates a number or a SIMD vector in place, and `+=` also \
                appends to a `string`. Write the operation out for any other type: `x = \
                …;`."
    );

    def_error!(
        bitwise_non_integer(lhs: &str, rhs: &str) = E0001,
        "This operator needs two integers, but got `{lhs}` and `{rhs}`",
        hint = "Convert both operands to an integer type first, for example with \
                `i32::from(x)`."
    );

    def_error!(
        vector_bitwise_shape_mismatch(lhs: &str, rhs: &str) = E0001,
        "This operator needs two integer vectors of the same type, but got `{lhs}` and `{rhs}`",
        hint = "Both sides need the same lane type, sign and number of lanes. Turn a \
                single number into a vector with `splat`, such as `i32x4::splat(x)`; only \
                the count of a shift may stay a single number."
    );

    def_error!(
        vector_shift_count_type(vector: &str, lane: &str, found: &str) = E0001,
        "Shift count for `{vector}` must be a `{vector}` or a `{lane}`, but got `{found}`",
        hint = "Convert the count: `… as {lane}`. A single count applies to every lane, \
                so it has the type of a lane."
    );

    /// An arithmetic operator over something that is no number. `culprit` is the
    /// type of the operand at fault, and the hint says how it becomes one.
    pub fn arithmetic_non_numeric(lhs: &str, rhs: &str, culprit: &HirType, span: Span) -> Self {
        let fix = match culprit {
            HirType::Future(_) => "Wait for the value of a `Future<T>` first: `await task`.",
            HirType::String => {
                "Read the number the string holds first: `s.toI32()`, `s.toI64()` or \
                 `s.toF64()`. Each raises a `ParseException` when the string holds none."
            }
            HirType::Bool => "Choose a number for each case first: `b ? 1 : 0`.",
            HirType::Nullable(_) => {
                "The value may be `null`: check it with `if (x != null)`, or give a fallback \
                 with `x ?? 0`."
            }
            _ => "Use a value that is an integer or a float, such as one field of it.",
        };
        Self::new(
            ErrorCode::E0001,
            format!("This operator needs two numbers, but got `{lhs}` and `{rhs}`"),
            span,
        )
        .with_hint(fix)
    }

    def_error!(
        vector_operand_mismatch(lhs: &str, rhs: &str) = E0001,
        "This operator needs two vectors of the same type, but got `{lhs}` and `{rhs}`",
        hint = "Both sides must have the same element type and the same number of lanes. Turn \
                a single number into a vector with `splat`, as in `f32x8::splat(x)`."
    );

    def_error!(
        signed_unsigned_mix(signed_ty: &str, unsigned_ty: &str) = E0037,
        "Cannot mix `{signed_ty}` and `{unsigned_ty}` in one operation: \
         one is signed, the other is not",
        hint = "Convert one side: `… as {unsigned_ty}` or `… as {signed_ty}`. It is never \
                done for you: the same bits read as `-1` when signed and as the largest \
                value when unsigned, so the result would silently change."
    );

    def_error!(
        comparison_unordered(lhs: &str, rhs: &str) = E0001,
        "`{lhs}` and `{rhs}` cannot be compared for order",
        hint = "Compare two numbers of the same type, converting one side with `as` if needed."
    );

    def_error!(
        equality_incompatible(lhs: &str, rhs: &str) = E0001,
        "`{lhs}` and `{rhs}` cannot be compared for equality",
        hint = "Compare two values of the same type, converting one side with `as` if needed."
    );

    def_error!(
        identity_on_value(ty: &str) = E0772,
        "`===` asks whether two names hold the same object, and `{ty}` is a value, not an \
         object",
        hint = "Use `==` or `!=` to compare what they hold. `===` and `!==` are for \
                objects, arrays, `Shared<T>`, `Weak<T>` and values typed by a trait."
    );

    def_error!(
        logical_compound_target_impure() = E0001,
        "`&&=`, `||=`, `??=` and `+=` on a `string` need a variable or a field on their left",
        hint = "Store the object in a variable first, then assign through that variable: \
                an index or a call on the left would run twice."
    );

    def_error!(
        logic_non_bool(side: &str, found: &str) = E0001,
        "Logical operator needs a `bool` on the {side}, but got `{found}`",
        hint = "Make the {side} operand a `bool`, such as a comparison like `x > 0`."
    );

    def_error!(
        negate_unsigned(ty: &str) = E0038,
        "`-` has no meaning on `{ty}`: an unsigned integer has no negative values",
        hint = "Declare the value with a signed type (`i32`, `i64`, …) if it can be \
                negative. Write `~x` to flip its bits, or `0 - x` for a subtraction from \
                zero, which wraps around."
    );

    def_error!(
        unary_invalid_operand(op: &str, found: &str) = E0001,
        "Unary `{op}` cannot be applied to a `{found}`",
        hint = "Apply `{op}` to a value of a type it accepts, such as a number or a `bool`."
    );

    def_error!(
        inc_dec_non_numeric(found: &str) = E0001,
        "`++` and `--` need a numeric operand, but got `{found}`",
        hint = "Use `++` or `--` on an integer variable, such as `var i : i32 = 0`. \
                For any other type, write the update out, as in `x = x + 1`."
    );

    def_error!(
        shift_count_too_wide(count: i128, width: u32, ty: &str) = E0001,
        "Shift count {count} is out of range for `{ty}`, which accepts counts below {width}",
        hint = "Use a shift count below {width}, or write a smaller literal count."
    );

    /// Right-hand side of integer `/` or `%` is a literal `0` — catch it at
    /// compile time, since integer division by zero traps. A non-literal
    /// divisor that turns out to be zero traps at run time through the guard in
    /// `axle_codegen_lowering::ops::div_guard`. Float `/` and `%` follow
    /// IEEE-754 and never raise this.
    pub fn division_by_zero(span: Span) -> Self {
        Self::new(ErrorCode::E0019, "Division or modulo by zero", span)
            .with_hint("Replace the literal `0` divisor, or guard the operation with an `if`.")
    }

    /// Literal `INT_MIN / -1` or `INT_MIN % -1` — the mathematical
    /// quotient (`-INT_MIN == INT_MAX + 1`) doesn't fit, and LLVM
    /// `sdiv` / `srem` produce poison values for this pair. Catch
    /// at sema so a typo `i32::MIN / -1` doesn't silently emit UB.
    pub fn division_overflow(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "Dividing the smallest integer by -1 overflows: the result does not fit the type",
            span,
        )
        .with_hint(
            "Convert to a wider type first, for example `(x as i64) / -1`, or change one of the literals.",
        )
    }

    /// `a == b` on an aggregate operand — a `struct`, a tuple, a fixed-size
    /// array, a SIMD vector, a function value, or a `T | null` over one against anything but
    /// `null`. There is no structural comparison to lower it to, and no
    /// derivation could supply one: which fields are part of a value's
    /// identity is a decision its author makes.
    pub fn equality_on_aggregate(ty: &str, span: Span) -> Self {
        Self::new(ErrorCode::E0761, format!("`{ty}` has no equality: `==` compares content, and only numbers, strings, payload-free enums and types with an `equals` have one"), span)
            .with_hint("Add `@derive(Eq)` to the type to compare it field by field, or write \
             `equals`. To ask whether two names hold the same object, use `===`. \
             A `T | null` may still be compared against `null`.")
    }
}
