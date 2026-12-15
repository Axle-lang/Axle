//! A test written with `&&`, `||` and `!` over comparisons, as one mask.
//!
//! Entry: a test, and for a select the value it picks when it holds and the one
//! it picks otherwise. Exit: the node holding the test's mask, or the one select
//! choosing between the two for every lane.
//!
//! ```text
//!   a && b     ──►   MaskBinary(And, mask(a), mask(b))
//!   a || b     ──►   MaskBinary(Or,  mask(a), mask(b))
//!   !a         ──►   MaskNot(mask(a))
//!   m          ──►   the temporary a `let m = <test>` bound
//!   a < b      ──►   Compare
//! ```
//!
//! Every clause is evaluated on every lane, where the scalar loop skips the
//! right one after a decisive left one. The engine refuses a clause that can
//! trap, and one that alone reads a place the iteration would not have read.

use axle_hir_core::ops::{LogicOp, UnaryOp};

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_kernel::vectorize::{Expr, ExprId, Lane, MaskOp, Unsupported};

use super::describer::Describer;

impl Describer<'_> {
    /// `taken` on the lanes where `test` holds, `otherwise` on the others.
    pub(super) fn select(
        &mut self,
        test: &HirExpr,
        taken: ExprId,
        otherwise: ExprId,
        lane: Lane,
    ) -> ExprId {
        let condition = self.mask(test);
        self.push(
            Expr::Select {
                condition,
                taken,
                otherwise,
            },
            lane,
        )
    }

    /// The lanes where `test` holds.
    pub(super) fn mask(&mut self, test: &HirExpr) -> ExprId {
        match &test.kind {
            HirExprKind::LogicBinary(logic) => {
                let lhs = self.mask(&logic.lhs);
                let rhs = self.mask(&logic.rhs);
                let op = match logic.op {
                    LogicOp::And => MaskOp::And,
                    LogicOp::Or => MaskOp::Or,
                };
                let lane = self.lane_of(lhs);
                self.push(Expr::MaskBinary { op, lhs, rhs }, lane)
            }
            HirExprKind::Unary(unary) if unary.op == UnaryOp::LogicalNot => {
                let operand = self.mask(&unary.operand);
                let lane = self.lane_of(operand);
                self.push(Expr::MaskNot { operand }, lane)
            }
            HirExprKind::Local(local) => match self.mask_temp(*local) {
                Some((temp, lane)) => self.push(Expr::Temp(temp), lane),
                None => match self.unmasked_flags.contains(local) {
                    true => self.opaque(Unsupported::Flag),
                    false => self.condition(test),
                },
            },
            _ => self.condition(test),
        }
    }

    /// Whether `e` is a test a mask can name: a comparison, a joined or negated
    /// test, or a read of a mask already named.
    pub(super) fn is_test(&self, e: &HirExpr) -> bool {
        match &e.kind {
            HirExprKind::CmpBinary(_) | HirExprKind::LogicBinary(_) => true,
            HirExprKind::Unary(unary) => unary.op == UnaryOp::LogicalNot,
            HirExprKind::Local(local) => self.mask_temp(*local).is_some(),
            _ => false,
        }
    }
}
