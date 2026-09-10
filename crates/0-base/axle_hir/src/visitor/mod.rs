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
    use crate::expr::HirArithBinary;
    use crate::expr::HirAwaitTimeout;
    use crate::expr::HirNullCoalesce;
    use crate::expr::ScalarSignedness;
    use crate::ops::ArithOp;
    use crate::HirAllocStrategy;
    use crate::HirLenSource;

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
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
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
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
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

    // ── Descent coverage (F5): a new *field* on an existing variant is
    //    not caught by `match` exhaustiveness, only by these tests. ──

    fn leaf(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(i128::from(id)),
        )
    }

    fn wrap(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), HirType::I32, kind)
    }

    /// Collects every visited expression node id, immutably.
    #[derive(Default)]
    struct IdCollector {
        ids: Vec<u32>,
    }
    impl HirVisit for IdCollector {
        fn visit_expr(&mut self, expr: &HirExpr) {
            self.ids.push(expr.id.0);
            walk_hir_expr(self, expr);
        }
    }

    /// Collects every visited expression node id, mutably.
    #[derive(Default)]
    struct IdCollectorMut {
        ids: Vec<u32>,
    }
    impl HirVisitMut for IdCollectorMut {
        fn visit_expr(&mut self, expr: &mut HirExpr) {
            self.ids.push(expr.id.0);
            walk_hir_expr_mut(self, expr);
        }
    }

    /// A tree covering several multi-field variants, each with
    /// distinct leaf ids per position so a dropped descent shows up as
    /// a missing id.
    fn multi_field_tree() -> HirExpr {
        // AwaitTimeout(future=1, millis=2)
        let await_timeout = wrap(
            10,
            HirExprKind::AwaitTimeout(HirAwaitTimeout {
                future: Box::new(leaf(1)),
                millis: Box::new(leaf(2)),
                unwind: Default::default(),
            }),
        );
        // ArrayRepeat(value=3, count=4)
        let array_repeat = wrap(
            11,
            HirExprKind::ArrayRepeat {
                value: Box::new(leaf(3)),
                count: Box::new(leaf(4)),
                uninit_ok: false,
                strategy: HirAllocStrategy::default(),
                fill_byte: None,
                headered: false,
            },
        );
        // NullCoalesce(lhs=AwaitTimeout, rhs=ArrayRepeat)
        wrap(
            12,
            HirExprKind::NullCoalesce(HirNullCoalesce {
                lhs: Box::new(await_timeout),
                rhs: Box::new(array_repeat),
                branchless: false,
            }),
        )
    }

    #[test]
    fn immutable_and_mutable_walkers_descend_identically() {
        let tree = multi_field_tree();
        let mut imm = IdCollector::default();
        imm.visit_expr(&tree);

        let mut tree_mut = multi_field_tree();
        let mut mu = IdCollectorMut::default();
        mu.visit_expr(&mut tree_mut);

        assert_eq!(
            imm.ids, mu.ids,
            "HirVisit and HirVisitMut must descend the same nodes"
        );
    }

    #[test]
    fn descends_into_both_await_timeout_fields() {
        let e = wrap(
            0,
            HirExprKind::AwaitTimeout(HirAwaitTimeout {
                future: Box::new(leaf(1)),
                millis: Box::new(leaf(2)),
                unwind: Default::default(),
            }),
        );
        let mut c = IntCounter::default();
        c.visit_expr(&e);
        assert_eq!(c.n, 2, "both `future` and `millis` are descended");
    }

    #[test]
    fn descends_into_both_array_repeat_fields() {
        let e = wrap(
            0,
            HirExprKind::ArrayRepeat {
                value: Box::new(leaf(1)),
                count: Box::new(leaf(2)),
                uninit_ok: false,
                strategy: HirAllocStrategy::default(),
                fill_byte: None,
                headered: false,
            },
        );
        let mut c = IntCounter::default();
        c.visit_expr(&e);
        assert_eq!(c.n, 2, "both `value` and `count` are descended");
    }

    #[test]
    fn descends_into_both_null_coalesce_operands() {
        let e = wrap(
            0,
            HirExprKind::NullCoalesce(HirNullCoalesce {
                lhs: Box::new(leaf(1)),
                rhs: Box::new(leaf(2)),
                branchless: false,
            }),
        );
        let mut c = IntCounter::default();
        c.visit_expr(&e);
        assert_eq!(c.n, 2, "both `lhs` and `rhs` are descended");
    }

    #[test]
    fn descends_into_both_index_lvalue_fields() {
        use crate::expr::{BoundsCheckPolicy, HirIndexExpr, IndexSignedness};
        let e = wrap(
            0,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(leaf(1)),
                idx: Box::new(leaf(2)),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::default(),
                len_source: HirLenSource::Unknown,
            }),
        );
        let mut c = IntCounter::default();
        c.visit_expr(&e);
        assert_eq!(c.n, 2, "both `receiver` and `idx` are descended");
    }
}
