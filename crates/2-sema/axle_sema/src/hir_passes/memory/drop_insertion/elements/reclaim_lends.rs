//! The uses of a candidate the reclaim proof clears without following them:
//! a scalar read through a buffer one of its elements holds, and the whole
//! array lent to a callee that keeps nothing.
//!
//! Entry: one expression of the body [`OwnershipScan`] is walking. Exit: the
//! operands still owed a visit. Both uses end inside the expression that makes
//! them, so no view of a slot outlives it for a later store to dangle.

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirCallTarget, HirExpr, HirExprKind};

use super::reclaim_proof::{OwnershipScan, Place};

impl OwnershipScan<'_> {
    /// `Some((place, slot index, inner index))` when `expr` reads a scalar
    /// **through** a buffer one of a candidate's elements holds —
    /// `arr[i].buf[k]`, `arr[i].buf.length`. The buffer's address is used and
    /// dropped inside the expression, so no view of it is left to dangle.
    pub(super) fn scalar_through_element_buffer<'e>(
        &self,
        expr: &'e HirExpr,
    ) -> Option<(Place, &'e HirExpr, Option<&'e HirExpr>)> {
        let (buffer, inner_idx) = match &expr.kind {
            HirExprKind::Index(index) => (index.receiver.as_ref(), Some(index.idx.as_ref())),
            HirExprKind::ArrayLen(len) => (len.receiver.as_ref(), None),
            _ => return None,
        };
        if expr.ty.can_carry_storage() {
            return None;
        }
        let (place, idx, _) = self.projected_element(buffer)?;
        Some((place, idx, inner_idx))
    }

    /// `true` when `arg` lends a candidate's whole buffer to a callee that keeps
    /// nothing (`CalleeReturns::lends_buffer_of`).
    fn lends_the_whole_array(
        &self,
        arg: &HirExpr,
        target: &HirCallTarget,
        position: usize,
    ) -> bool {
        self.place(arg).is_some() && self.callees.lends_buffer_of(&arg.ty, target, position)
    }

    /// Walk what `expr` holds, stepping over an array lent whole to a call —
    /// [`Self::lends_the_whole_array`]. Every other operand is walked as it
    /// would be.
    pub(super) fn walk_operands(&mut self, expr: &HirExpr) {
        let HirExprKind::Call(call) = &expr.kind else {
            return walk_hir_expr(self, expr);
        };
        let lends_any = call
            .args
            .iter()
            .enumerate()
            .any(|(position, arg)| self.lends_the_whole_array(arg, &call.target, position));
        // A lend names its callee, so the target holds no expression to walk.
        if !lends_any {
            return walk_hir_expr(self, expr);
        }
        for (position, arg) in call.args.iter().enumerate() {
            if !self.lends_the_whole_array(arg, &call.target, position) {
                self.visit_expr(arg);
            }
        }
    }
}
