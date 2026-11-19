//! The overflow claim a covered index's root operation may carry.
//!
//! **Entry**: the index of an access a precheck covers, whose formed value the
//! precheck proves lies in `[0, 2^(bits−1))`. **Exit**: the root `+` or `-` of
//! that index stamped with the [`ArithExactness`] its operands' signs justify,
//! every other node untouched.
//!
//! The precheck's argument is modular — the formed index equals its true value
//! *modulo* `2^bits`, whichever intermediate sum wrapped — so the result's
//! range says nothing about the operation alone: `-120 - 20` wraps to `116` in
//! 8 bits. The operands' signs do. With `r ≥ 0` the result:
//!
//! - `x + y` cannot have overflowed as signed when one operand is `≥ 0`: a sum
//!   of mixed signs never overflows, and two non-negative ones that did would
//!   have wrapped below zero. Both `≥ 0` and it is exact unsigned too.
//! - `x - y` cannot have overflowed as signed when `x ≥ 0`: only a negative `y`
//!   could push it past the top, and that wrap lands below zero. With `y ≥ 0`
//!   as well, `x ≥ y`, so the unsigned difference is exact.
//! - `x * y` and `x << y` can wrap onto any value, non-negative operands
//!   included (`100 · 3` is `44` in 8 bits), so no sign argument reaches them.
//!
//! An operand is known `≥ 0` when it is a non-negative literal, an array
//! length, a local the body's non-negativity facts hold on every run
//! (`relational::proven_nonneg_locals` under `NonnegPremise::ValuesOnly`: a
//! flag resting on a run being short would make a wrapped add poison), or a
//! value widened from an unsigned type. Anything else is unknown, which claims
//! less, never more.

use std::collections::HashSet;

use axle_hir::{ArithExactness, ArithOp, HirExpr, HirExprKind, LocalId};

use crate::hir_analyses::nonneg_facts::literal_proves_nonneg;

use super::nest::preserves_value;

/// Stamp the root operation of the covered index `idx`, looking through the
/// widenings that keep its value. An index that computes nothing (a place, an
/// induction) has no operation to stamp.
pub(super) fn mark_exact(idx: &mut HirExpr, nonneg: &HashSet<LocalId>) {
    let ty = idx.ty.clone();
    match &mut idx.kind {
        HirExprKind::Cast(c) if preserves_value(&c.expr.ty, &ty) => mark_exact(&mut c.expr, nonneg),
        HirExprKind::ArithBinary(b) => {
            let lhs = known_nonneg(&b.lhs, nonneg);
            let rhs = known_nonneg(&b.rhs, nonneg);
            b.exactness = match b.op {
                ArithOp::Add | ArithOp::Sub if lhs && rhs => ArithExactness::NoWrap,
                ArithOp::Add if lhs || rhs => ArithExactness::NoSignedWrap,
                ArithOp::Sub if lhs => ArithExactness::NoSignedWrap,
                ArithOp::Add | ArithOp::Sub | ArithOp::Mul | ArithOp::Div | ArithOp::Mod => {
                    ArithExactness::Wrapping
                }
            };
        }
        _ => {}
    }
}

/// `true` when `e`'s machine value is provably `≥ 0`.
fn known_nonneg(e: &HirExpr, nonneg: &HashSet<LocalId>) -> bool {
    match &e.kind {
        HirExprKind::IntLiteral(_) => literal_proves_nonneg(e).is_some(),
        HirExprKind::ArrayLen(_) => true,
        HirExprKind::Local(id) => nonneg.contains(id),
        HirExprKind::Cast(c) if preserves_value(&c.expr.ty, &e.ty) => {
            c.expr.ty.int_kind().is_some_and(|k| !k.is_signed()) || known_nonneg(&c.expr, nonneg)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
