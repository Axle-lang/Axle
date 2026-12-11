//! What an indexed access must check before it touches a buffer, and how its
//! index is widened.

mod bounds_check;
mod index_signedness;

pub use bounds_check::BoundsCheckPolicy;
pub use index_signedness::IndexSignedness;
