//! HIR operator lowering: arith, cmp, bit, unary.
//!
//! Logic (`&&` / `||`) lives in a separate module because short-circuit
//! semantics need basic-block branching.
//!
//! - [`mod@arith`]: `+ - * / %`, integer / float dispatch, per-block CSE cache.
//! - [`div_guard`]: the div / rem UB guards and the reading of the node's
//!   stamped division facts into an emission plan.
//! - [`mod@cmp`]: comparisons (numeric + pointer-pair shortcut).
//! - [`mod@bit_vector`]: bitwise, shift and `~` over integer-lane vectors.
//! - [`mod@atomic`], [`mod@float_intrinsic`]: the stdlib atomic-cell methods and float
//!   intrinsics lowered inline.
//! - [`mod@bit`]: scalar bitwise ops; [`mod@unary`]: `-x`, `!x`, `~x`.

mod arith;
mod atomic;
mod bit;
mod bit_vector;
pub(crate) mod cmp;
mod const_div;
mod div_guard;
mod float_intrinsic;
mod guard_msg;
mod magic_div;
pub(crate) mod overflow;
mod unary;
mod vector_div_guard;
mod vector_math;

pub(crate) use arith::{arith, arith_float, arith_int, arith_vector, ArithOperands};
pub(crate) use atomic::lower as lower_atomic;
pub(crate) use bit::bit;
pub(crate) use bit_vector::{bit_vector, complement_vector, VectorBitOperands};
pub(crate) use cmp::cmp;
pub(crate) use div_guard::{DivGuardClauses, DivPlan};
pub(crate) use float_intrinsic::lower as lower_float_intrinsic;
pub(crate) use overflow::{lower_int, CheckedOp, IntOperands, OverflowPlan};
pub(crate) use unary::unary;
pub(crate) use vector_math::{lower as lower_vector_math, offered as offered_vector_math};

#[cfg(test)]
mod tests;
