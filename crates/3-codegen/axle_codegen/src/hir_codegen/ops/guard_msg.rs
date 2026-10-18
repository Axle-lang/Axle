//! Runtime panic messages for the division divisor guards.
//!
//! Each string is baked into the binary via `axle_panic_msg` and
//! printed to stderr when a `/` or `%` hits a zero divisor (or the
//! `INT_MIN / -1` signed-overflow shape). Centralised here so the
//! scalar (`arith.rs`) and lane-wise vector (`vector_div_guard.rs`)
//! guards phrase the same failure identically and a wording change
//! touches one place rather than five call sites.

/// Scalar signed `/` `%`: zero divisor or `INT_MIN / -1` overflow.
pub(super) const SIGNED_DIV: &str =
    "signed division: divisor is zero or operands trigger INT_MIN / -1 overflow";

/// Scalar signed `/` `%` whose operands cannot form `INT_MIN / -1`: zero divisor.
pub(super) const SIGNED_DIV_ZERO: &str = "signed division: divisor is zero";

/// Scalar unsigned `/` `%`: zero divisor. No `INT_MIN / -1` case —
/// that shape is not UB for `udiv`/`urem`.
pub(super) const UNSIGNED_DIV: &str = "unsigned division: divisor is zero";

/// Scalar float `/` `%`: zero divisor.
pub(super) const FLOAT_DIV: &str = "float division: divisor is zero";

/// Vector float `/` `%`: a lane divisor is zero.
pub(super) const VEC_FLOAT_DIV: &str = "vector float division: a lane divisor is zero";

/// Vector unsigned int `/` `%`: a lane divisor is zero (no
/// `INT_MIN / -1` case — not UB for `udiv`/`urem`).
pub(super) const VEC_UNSIGNED_DIV: &str = "vector unsigned division: a lane divisor is zero";

/// Vector signed int `/` `%`: a lane divisor is zero or the
/// `INT_MIN / -1` overflow shape.
pub(super) const VEC_SIGNED_DIV: &str =
    "vector signed division: a lane divisor is zero or triggers INT_MIN / -1 overflow";
