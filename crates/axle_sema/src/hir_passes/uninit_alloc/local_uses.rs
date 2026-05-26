//! `LocalId` reference scanner shared by the uninit-alloc detection
//! gates. Rides `HirVisit` so every HIR variant is covered without
//! re-implementing walker logic here.

use axle_hir::visitor::HirVisit;
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirStmt, LocalId};

/// Visitor that flips `found = true` the first time it sees a
/// reference to `target`.
struct LocalUseFinder {
    target: LocalId,
    found: bool,
}

impl HirVisit for LocalUseFinder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        if let HirExprKind::Local(id) = &expr.kind {
            if *id == self.target {
                self.found = true;
                return;
            }
        }
        axle_hir::visitor::walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if self.found {
            return;
        }
        if let HirLValue::Local(id) = lvalue {
            if *id == self.target {
                self.found = true;
                return;
            }
        }
        axle_hir::visitor::walk_hir_lvalue(self, lvalue);
    }
}

pub(super) fn expr_references_local(expr: &HirExpr, local: LocalId) -> bool {
    let mut f = LocalUseFinder {
        target: local,
        found: false,
    };
    f.visit_expr(expr);
    f.found
}

pub(super) fn stmt_references_local(stmt: &HirStmt, local: LocalId) -> bool {
    let mut f = LocalUseFinder {
        target: local,
        found: false,
    };
    f.visit_stmt(stmt);
    f.found
}
