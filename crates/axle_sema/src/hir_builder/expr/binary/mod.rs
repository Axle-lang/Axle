//! Binary-operator dispatch: arith / bit / cmp / logic / range.
//!
//! Each operator family lives in its own thematic module ; this
//! `binary/` subdirectory is the S-05 audit's grouping of what
//! used to be 5 flat `*_binary.rs` files at the `expr/` root.

pub mod arith;
pub mod bit;
pub mod cmp;
pub mod logic;
pub mod range;
