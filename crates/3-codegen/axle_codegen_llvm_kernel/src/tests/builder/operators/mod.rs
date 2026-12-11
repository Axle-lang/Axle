//! Arithmetic, casts, flags and lane operations.

mod abi64;
pub(in crate::tests::builder) mod arith_ops;
mod arith_widths;
mod casts;
mod folded_arithmetic;
mod fp_flags;
mod int_flags;
mod mulhi;
mod overflow;
mod vector;
