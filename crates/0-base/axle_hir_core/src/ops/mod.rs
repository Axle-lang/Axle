//! The operators of the language: the ones that compute a value, and the ones
//! that update a place.

mod operators;
mod update;

pub use operators::{ArithOp, BitOp, CastKind, CmpOp, LogicOp, UnaryOp};
pub use update::{CompoundOp, IncDecOp};
