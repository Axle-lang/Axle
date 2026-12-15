//! A condition written with `&&`, `||` and `!` over comparisons, as selects.
//!
//! Entry: a test, the value it selects when it holds and the one it selects
//! otherwise. Exit: the one node choosing between the two for every lane. The
//! engine's select takes a single comparison, so a compound test is spelled as
//! the selects the scalar control flow would take:
//!
//! ```text
//!   a && b ? x : y     ──►   a ? (b ? x : y) : y
//!   a || b ? x : y     ──►   a ? x : (b ? x : y)
//!   !a     ? x : y     ──►   a ? y : x
//! ```
//!
//! Every clause is evaluated on every lane, where the scalar loop skips the
//! right one after a decisive left one. That is the same licence a select
//! already takes with its arms: the engine refuses a clause that can trap, and
//! a load the loop's range proves in bounds is in bounds whatever the left
//! clause answered.

use axle_hir_core::ops::{LogicOp, UnaryOp};

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_kernel::vectorize::{Expr, ExprId, Lane, Unsupported};

use super::describer::Describer;

/// The most comparisons one test may chain. Each one repeats the arms it does
/// not decide, so the rebuilt expression grows with the chain.
const MAX_CLAUSES: usize = 8;

/// A test, asked how many comparisons it chains.
struct Condition<'a> {
    test: &'a HirExpr,
}

impl Condition<'_> {
    /// The comparisons `&&`, `||` and `!` join: `1` for a test that is none of
    /// the three.
    fn clauses(&self) -> usize {
        match &self.test.kind {
            HirExprKind::LogicBinary(logic) => {
                let lhs = Condition { test: &logic.lhs };
                let rhs = Condition { test: &logic.rhs };
                lhs.clauses() + rhs.clauses()
            }
            HirExprKind::Unary(unary) if unary.op == UnaryOp::LogicalNot => {
                let operand = Condition {
                    test: &unary.operand,
                };
                operand.clauses()
            }
            _ => 1,
        }
    }
}

impl Describer<'_> {
    /// `taken` on the lanes where `test` holds, `otherwise` on the others.
    pub(super) fn select(
        &mut self,
        test: &HirExpr,
        taken: ExprId,
        otherwise: ExprId,
        lane: Lane,
    ) -> ExprId {
        let clauses = Condition { test }.clauses();
        if clauses > MAX_CLAUSES {
            return self.opaque(Unsupported::Expression);
        }
        self.select_clauses(test, taken, otherwise, lane)
    }

    fn select_clauses(
        &mut self,
        test: &HirExpr,
        taken: ExprId,
        otherwise: ExprId,
        lane: Lane,
    ) -> ExprId {
        match &test.kind {
            HirExprKind::LogicBinary(logic) => match logic.op {
                LogicOp::And => {
                    let both = self.select_clauses(&logic.rhs, taken, otherwise, lane);
                    self.select_clauses(&logic.lhs, both, otherwise, lane)
                }
                LogicOp::Or => {
                    let either = self.select_clauses(&logic.rhs, taken, otherwise, lane);
                    self.select_clauses(&logic.lhs, taken, either, lane)
                }
            },
            HirExprKind::Unary(unary) if unary.op == UnaryOp::LogicalNot => {
                self.select_clauses(&unary.operand, otherwise, taken, lane)
            }
            _ => {
                let condition = self.condition(test);
                self.push(
                    Expr::Select {
                        condition,
                        taken,
                        otherwise,
                    },
                    lane,
                )
            }
        }
    }
}
