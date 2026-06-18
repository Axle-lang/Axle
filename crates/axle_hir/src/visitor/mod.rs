//! HIR visitors — `HirVisit` (read-only) and `HirVisitMut` (in-place).
//!
//! One exhaustive walker exposed, each pass implements only the
//! hooks it cares about. Default implementations delegate to free
//! `walk_hir_*` functions that match exhaustively on every variant;
//! adding a new `HirExprKind` / `HirStmtKind` variant forces a
//! compile error in the walker until handled, so passes cannot
//! silently drop new shapes.
//!
//! The immutable half lives in [`visit`], the mutable mirror in
//! [`visit_mut`]. Both are re-exported here so existing
//! `use axle_hir::visitor::*` consumers keep working without source
//! changes.

mod rewrite;
mod visit;
mod visit_mut;

pub use rewrite::{
    rewrite_value_blocks, rewrite_value_blocks_in_stmt, walk_block_rewrite, walk_stmt_rewrite,
    HirStmtRewrite,
};
pub use visit::{
    walk_hir_block, walk_hir_catch_clause, walk_hir_expr, walk_hir_field_init, walk_hir_function,
    walk_hir_lambda, walk_hir_lvalue, walk_hir_match_arm, walk_hir_pattern, walk_hir_program,
    walk_hir_resource_decl, walk_hir_stmt, HirVisit,
};
pub use visit_mut::{
    walk_hir_block_mut, walk_hir_catch_clause_mut, walk_hir_expr_mut, walk_hir_field_init_mut,
    walk_hir_function_mut, walk_hir_lambda_mut, walk_hir_lvalue_mut, walk_hir_match_arm_mut,
    walk_hir_pattern_mut, walk_hir_program_mut, walk_hir_resource_decl_mut, walk_hir_stmt_mut,
    HirVisitMut,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expr::{HirExpr, HirExprKind};
    use crate::ids::HirNodeId;
    use crate::ty::HirType;
    use axle_diagnostics::Span;

    /// Counts IntLiteral nodes to exercise the read-only walker.
    #[derive(Default)]
    struct IntCounter {
        n: usize,
    }

    impl HirVisit for IntCounter {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if matches!(expr.kind, HirExprKind::IntLiteral(_)) {
                self.n += 1;
            }
            walk_hir_expr(self, expr);
        }
    }

    #[test]
    fn counts_int_literal_in_arith_tree() {
        let one = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(1),
        );
        let two = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(2),
        );
        let sum = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(crate::expr::HirArithBinary {
                op: crate::ops::ArithOp::Add,
                lhs: Box::new(one),
                rhs: Box::new(two),
                unified_ty: HirType::I32,
            }),
        );

        let mut c = IntCounter::default();
        c.visit_expr(&sum);
        // One root ArithBinary that descends into two IntLiterals.
        assert_eq!(c.n, 2);
    }

    /// Renames every IntLiteral's value to `0` to exercise the
    /// mutable walker.
    struct IntZeroer;

    impl HirVisitMut for IntZeroer {
        fn visit_expr(&mut self, expr: &mut HirExpr) {
            if let HirExprKind::IntLiteral(v) = &mut expr.kind {
                *v = 0;
            }
            walk_hir_expr_mut(self, expr);
        }
    }

    #[test]
    fn mutable_walker_rewrites_literals() {
        let mut lit = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(42),
        );
        IntZeroer.visit_expr(&mut lit);
        assert!(matches!(lit.kind, HirExprKind::IntLiteral(0)));
    }

    /// Records the order in which `visit_expr_post` fires, proving
    /// (a) it runs for every node the default `visit_expr` walks,
    /// (b) the order is post-order (children before parents).
    #[derive(Default)]
    struct PostOrderRecorder {
        seen: Vec<u32>,
    }

    impl HirVisit for PostOrderRecorder {
        fn visit_expr_post(&mut self, expr: &HirExpr) {
            self.seen.push(expr.id.0);
        }
    }

    #[test]
    fn visit_expr_post_fires_post_order() {
        let one = HirExpr::new(
            HirNodeId::new(10),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(1),
        );
        let two = HirExpr::new(
            HirNodeId::new(11),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(2),
        );
        let sum = HirExpr::new(
            HirNodeId::new(12),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(crate::expr::HirArithBinary {
                op: crate::ops::ArithOp::Add,
                lhs: Box::new(one),
                rhs: Box::new(two),
                unified_ty: HirType::I32,
            }),
        );

        let mut r = PostOrderRecorder::default();
        r.visit_expr(&sum);

        // Children fire before the parent — that's the contract
        // distinguishing `visit_expr_post` from `visit_expr`.
        assert_eq!(r.seen, vec![10, 11, 12]);
    }
}
