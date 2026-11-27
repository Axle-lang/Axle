//! Runtime panic messages for the integer division divisor guards, baked into the
//! binary through `axle_panic_msg`. Shared by the scalar and lane-wise vector
//! guards so the same failure reads the same on both.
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
