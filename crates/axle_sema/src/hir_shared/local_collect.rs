//! Shared HIR-walk collectors — the reusable "walk a subtree, gather the
//! locals" helpers that retire the per-pass bespoke `impl HirVisit`
//! structs. A pass wanting the set of locals a value reads calls
//! [`collect_local_reads`] instead of re-declaring a one-off visitor.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, LocalId};
use std::collections::HashSet;

/// Every `LocalId` that appears as a read (a `Local(id)` expression)
/// anywhere in `expr`'s subtree. Write targets are *not* included — a
/// pass that also needs assignment lvalues wants a different walk.
pub(crate) fn collect_local_reads(expr: &HirExpr) -> HashSet<LocalId> {
    struct Reads(HashSet<LocalId>);
    impl HirVisit for Reads {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Local(id) = expr.kind {
                self.0.insert(id);
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut r = Reads(HashSet::new());
    r.visit_expr(expr);
    r.0
}

/// Every `LocalId` written (an assignment target whose root resolves to a
/// bare local) anywhere in `block`. A `Field` / `Index` / `Deref` write
/// reaches its root through a receiver the canonical descent visits as a
/// read, so only a direct `Local` write target lands here.
pub(crate) fn collect_local_writes(block: &HirBlock) -> HashSet<LocalId> {
    struct Writes(HashSet<LocalId>);
    impl HirVisit for Writes {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let Some(id) = expr.lvalue_write_target().and_then(HirLValue::as_local) {
                self.0.insert(id);
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut w = Writes(HashSet::new());
    walk_hir_block(&mut w, block);
    w.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirNodeId, HirType};

    fn expr(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), HirType::I32, kind)
    }

    #[test]
    fn a_local_leaf_collects_its_id() {
        let e = expr(5, HirExprKind::Local(LocalId::new(5)));
        assert_eq!(collect_local_reads(&e), HashSet::from([LocalId::new(5)]));
    }

    #[test]
    fn a_non_local_leaf_collects_nothing() {
        let lit = expr(1, HirExprKind::IntLiteral(0));
        assert!(collect_local_reads(&lit).is_empty());
    }
}
