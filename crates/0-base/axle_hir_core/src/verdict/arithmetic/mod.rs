//! What an integer operation may assume about its operands and owes when
//! its result does not fit.

mod arith;
mod div;
mod int_extremum;
mod range;
mod signedness;

pub use arith::{ArithFit, ArithOverflow, OverflowSafety, PlainOverflow};
pub use div::{DivFacts, DivGuard};
pub use int_extremum::IntExtremum;
pub use range::{AnnouncedRange, ProvenRange};
pub use signedness::{NarrowingFit, RangeSignedness};
