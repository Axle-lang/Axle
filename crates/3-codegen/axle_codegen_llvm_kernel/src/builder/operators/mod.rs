//! Computing on values: arithmetic, bitwise, casts, compares, and the flags
//! each may carry.

pub(super) mod abi64;
pub(super) mod aggregate;
pub(super) mod arith;
pub(super) mod bitwise;
pub(super) mod casts;
pub(super) mod compare;
pub(super) mod deinterleave;
pub(super) mod flags;
pub(super) mod fp_flags;
pub(super) mod horizontal;
pub(super) mod overflow;
pub(super) mod vector;
