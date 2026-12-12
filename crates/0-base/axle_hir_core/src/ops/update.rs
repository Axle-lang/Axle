//! The operators that update a place: the compound assignments and the
//! increments.

use crate::ops::{ArithOp, BitOp};

/// Operator family carried by [`HirCompoundExpr`] — either an
/// arithmetic op (`+=`, `-=`, `*=`, `/=`, `%=`) or a bitwise op
/// (`|=`, `&=`, `^=`, `<<=`, `>>=`). Unifying both under one HIR
/// variant lets codegen reuse the single read-modify-write path
/// (one `lvalue_ptr` evaluation, one load, one store) for both
/// families. A separate `Assign(BitBinary(target_read, rhs))`
/// desugaring would re-evaluate any side effects in the target's
/// index / field path twice; the unified variant evaluates the
/// lvalue once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CompoundOp {
    Arith(ArithOp),
    Bit(BitOp),
}

/// Kind of pre/post increment or decrement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum IncDecOp {
    PreInc,
    PreDec,
    PostInc,
    PostDec,
}
