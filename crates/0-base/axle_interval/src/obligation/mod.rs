//! Questions asked of proven intervals: does a result fit its window, and how
//! many iterations can a counted range yield.
//!
//! Entry: the intervals a caller's analysis proved. Exit: a verdict or a
//! ceiling as a value; "unproven" is an answer, never a panic.

pub mod arith_fit;
mod trip;

pub use trip::{trip_ceiling, RangeInclusion};
