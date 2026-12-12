//! The no-overflow verdict a covered index's root operation may carry.
//!
//! **Entry**: the index of an access a precheck covers, whose formed value the
//! precheck proves lies in `[0, 2^(bits−1))`. **Exit**: the root `+` or `-` of
//! that index of a **signed** operation stamped [`ArithFit::Proven`] or
//! [`ArithFit::ProvenBothWays`] when its operands' signs justify it, every other
//! node untouched.
//!
//! The precheck's argument is modular — the formed index equals its true value
//! *modulo* `2^bits`, whichever intermediate sum wrapped — so the result's
//! range says nothing about the operation alone: `-120 - 20` wraps to `116` in
//! 8 bits. The operands' signs do. With `r ≥ 0` the result:
//!
//! - `x + y` cannot have overflowed as signed when one operand is `≥ 0`: a sum
//!   of mixed signs never overflows, and two non-negative ones that did would
//!   have wrapped below zero. With both `≥ 0` the sum also stays inside the
//!   unsigned window ([`ArithFit::ProvenBothWays`]).
//! - `x - y` cannot have overflowed as signed when `x ≥ 0`: only a negative `y`
//!   could push it past the top, and that wrap lands below zero. With `y ≥ 0`
//!   as well, `x ≥ y`, so the difference also stays inside the unsigned window
//!   ([`ArithFit::ProvenBothWays`]).
//! - `x * y` and `x << y` can wrap onto any value, non-negative operands
//!   included (`100 · 3` is `44` in 8 bits), so no sign argument reaches them.
//!
//! An unsigned operation is never proven here: the modular argument lets a sum
//! of two non-negative operands wrap onto a covered value (`254 + 3` is `1` in 8
//! bits), and a no-wrap flag on such a sum is `poison`.
//!
//! An operand is known `≥ 0` when it is a non-negative literal, an array
//! length, a local the body's non-negativity facts hold on every run
//! (`relational::proven_nonneg_locals` under `NonnegPremise::ValuesOnly`: a
//! flag resting on a run being short would make a wrapped add poison), or a
//! value widened from an unsigned type. Anything else is unknown, which claims
//! less, never more.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::ArithOp;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::ScalarSignedness;
use axle_hir_core::verdict::ArithFit;

use axle_hir::expr::{HirExpr, HirExprKind};

use crate::hir_analyses::nonneg_facts::literal_proves_nonneg;

use super::nest::preserves_value;

/// Stamp the root operation of the covered index `idx`, looking through the
/// widenings that keep its value. An index that computes nothing (a place, an
/// induction) has no operation to stamp.
pub(super) fn mark_exact(idx: &mut HirExpr, nonneg: &HashSet<LocalId>) {
    let ty = idx.ty.clone();
    if let HirExprKind::Cast(c) = &mut idx.kind {
        if preserves_value(&c.expr.ty, &ty) {
            mark_exact(&mut c.expr, nonneg);
        }
        return;
    }
    let HirExprKind::ArithBinary(b) = &mut idx.kind else {
        return;
    };
    let lhs = known_nonneg(&b.lhs, nonneg);
    let rhs = known_nonneg(&b.rhs, nonneg);
    let fit = match (b.unified_ty.int_kind(), b.unified_ty.scalar_signedness()) {
        (Some(_), ScalarSignedness::Signed) => match b.op {
            ArithOp::Add | ArithOp::Sub if lhs && rhs => ArithFit::ProvenBothWays,
            ArithOp::Add if lhs || rhs => ArithFit::Proven,
            ArithOp::Sub if lhs => ArithFit::Proven,
            ArithOp::Add | ArithOp::Sub | ArithOp::Mul | ArithOp::Div | ArithOp::Mod => {
                ArithFit::Unproven
            }
        },
        // The argument is modular, so an unsigned sum or difference can have
        // wrapped onto a covered value (`254 + 3` is `1` in 8 bits): no operand
        // sign proves it. A type with no integer kind has no window to prove
        // against.
        (Some(_), ScalarSignedness::Unsigned)
        | (None, ScalarSignedness::Signed | ScalarSignedness::Unsigned) => ArithFit::Unproven,
    };
    if fit.is_proven() {
        b.exactness.set_fit(Stamped::new(
            fit,
            PassId::LoopBoundsHoist,
            Reason::HoistedPrecheck,
        ));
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
