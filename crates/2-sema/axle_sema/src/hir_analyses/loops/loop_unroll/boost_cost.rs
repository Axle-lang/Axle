//! Cost gate on the random-access unroll boost.
//!
//! The boost copies the loop body `RANDOM_ACCESS_UNROLL_FACTOR` times to put
//! several index-then-load chains in flight. That pays when the chain is most of
//! the body and loses when it is not, so a loop earns the boost only if it is
//! both small and free of calls:
//!
//! - a call is a sequencing point the extra copies cannot overlap, and every
//!   copy duplicates its call site — a table built from a libm routine is the
//!   typical loss;
//! - a large body makes the chain a small share of what is copied.
//!
//! Both answers read the body's own shape, so the verdict does not move when a
//! later pass inlines the loop into a caller.

use axle_common::limits::RANDOM_ACCESS_BOOST_BODY_COST_MAX;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirCallTarget, HirExpr, HirExprKind, HirStmt};

/// `true` when `body` is small enough, and call-free enough, for the
/// random-access boost to be a gain.
///
/// SIMD vector builtins are not calls here: they lower to inline vector
/// instructions, not to a call site.
pub(super) fn body_earns_boost(body: &HirBlock) -> bool {
    let mut shape = BodyShape::default();
    shape.visit_block(body);
    !shape.has_call && shape.cost <= RANDOM_ACCESS_BOOST_BODY_COST_MAX
}

/// What the walk measures: statements plus expressions (saturating, so a
/// pathological body cannot wrap back under the bound), and whether any call
/// site was seen.
#[derive(Default)]
struct BodyShape {
    cost: u32,
    has_call: bool,
}

impl HirVisit for BodyShape {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.cost = self.cost.saturating_add(1);
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.cost = self.cost.saturating_add(1);
        if let HirExprKind::Call(call) = &expr.kind {
            if !matches!(call.target, HirCallTarget::VectorBuiltin { .. }) {
                self.has_call = true;
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{CallEffect, FunctionId, HirCallExpr, HirNodeId, HirStmtKind, HirType};

    use super::*;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn statement(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    fn block_of(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn call_to(target: HirCallTarget) -> HirExpr {
        expr(HirExprKind::Call(HirCallExpr {
            target,
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }))
    }

    #[test]
    fn test_body_earns_boost_small_call_free_body_is_true() {
        let body = block_of(vec![statement(expr(HirExprKind::IntLiteral(1)))]);
        assert!(body_earns_boost(&body));
    }

    #[test]
    fn test_body_earns_boost_body_over_the_cost_bound_is_false() {
        let stmts = (0..=RANDOM_ACCESS_BOOST_BODY_COST_MAX)
            .map(|_| statement(expr(HirExprKind::IntLiteral(1))))
            .collect();
        assert!(!body_earns_boost(&block_of(stmts)));
    }

    #[test]
    fn test_body_earns_boost_body_holding_a_call_is_false() {
        let target = HirCallTarget::Function(FunctionId::new(0));
        let body = block_of(vec![statement(call_to(target))]);
        assert!(!body_earns_boost(&body));
    }

    #[test]
    fn test_body_earns_boost_vector_builtin_is_not_a_call() {
        use axle_hir::{VectorElem, VectorOp, VectorShape};
        let target = HirCallTarget::VectorBuiltin {
            shape: VectorShape::new(VectorElem::F32, 4),
            op: VectorOp::Store,
        };
        let body = block_of(vec![statement(call_to(target))]);
        assert!(body_earns_boost(&body));
    }
}
