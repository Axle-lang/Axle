//! Transfer functions: what an integer operation does to an [`Interval`].
//!
//! Entry: operand intervals. Exit: a sound superset of every concrete result,
//! saturating to ∓∞ instead of wrapping. One family per file, each a further
//! `impl Interval`.

mod arithmetic;
mod bitwise;
mod convert;
mod refinement;

pub use convert::{IntConversion, OutOfRange};
