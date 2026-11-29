//! Runtime panic messages for the integer division divisor guards and the integer
//! overflow guards, baked into the binary through `axle_panic_msg`. Shared by the
//! scalar and lane-wise vector guards so the same failure reads the same on both.
//!
//! A message names the failure the source can hit, never the instruction that
//! carries the division: a signed division whose operands are proven
//! non-negative lowers to `udiv`, and its zero divisor is still a division by
//! zero of an `i32`.

/// Scalar `/` `%` whose divisor may be zero and whose operands may form
/// `MIN / -1`, the one signed quotient that does not fit its type.
pub(super) const DIV_ZERO_OR_OVERFLOW: &str =
    "integer division: divisor is zero, or MIN / -1 overflows";

/// Scalar `/` `%` whose divisor may be zero, and nothing else.
pub(super) const DIV_ZERO: &str = "integer division: divisor is zero";

/// Vector `/` `%` with a lane divisor that may be zero, and nothing else.
pub(super) const VEC_DIV_ZERO: &str = "vector integer division: a lane divisor is zero";

/// Vector `/` `%` with a lane divisor that may be zero or form `MIN / -1`.
pub(super) const VEC_DIV_ZERO_OR_OVERFLOW: &str =
    "vector integer division: a lane divisor is zero, or MIN / -1 overflows";

/// What a trapping integer operation is called in its message.
#[derive(Debug, Clone, Copy)]
pub(super) enum OverflowingOperation {
    Addition,
    Subtraction,
    Multiplication,
    Negation,
}

impl OverflowingOperation {
    fn noun(self) -> &'static str {
        match self {
            OverflowingOperation::Addition => "addition",
            OverflowingOperation::Subtraction => "subtraction",
            OverflowingOperation::Multiplication => "multiplication",
            OverflowingOperation::Negation => "negation",
        }
    }
}

/// `integer overflow in i32 addition`: the operation whose exact result did not
/// fit, and the type that could not hold it. `ty` is the source spelling of the
/// integer type (`i32`, `u8`).
pub(super) fn integer_overflow(ty: &str, operation: OverflowingOperation) -> String {
    format!("integer overflow in {ty} {}", operation.noun())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_integer_overflow_names_the_type_and_the_operation() {
        assert_eq!(
            integer_overflow("i32", OverflowingOperation::Addition),
            "integer overflow in i32 addition"
        );
        assert_eq!(
            integer_overflow("u8", OverflowingOperation::Negation),
            "integer overflow in u8 negation"
        );
    }
}
