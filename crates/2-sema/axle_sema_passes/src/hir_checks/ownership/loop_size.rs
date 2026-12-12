//! How many statements and expressions a loop holds: the size a loop-header
//! fixpoint argues its turn bound from.
//!
//! A turn of an ownership walk changes the header state only at a place the loop
//! names, and every place is named by an expression, so the node count caps how
//! many places and how many sites of one consumption the ascent can involve.
//! Entry: a loop statement or the parts of one. Exit: the count, saturating.

use axle_hir::expr::HirExpr;
use axle_hir::stmt::HirStmt;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::cfg::loop_parts::LoopParts;

/// The nodes met so far while walking one loop.
#[derive(Default)]
pub(super) struct LoopSize {
    nodes: usize,
}

impl LoopSize {
    /// The nodes of a loop statement, itself included.
    pub(super) fn of_stmt(stmt: &HirStmt) -> usize {
        let mut size = LoopSize::default();
        size.visit_stmt(stmt);
        size.nodes
    }

    /// The nodes of the test, the body and the update of a loop.
    pub(super) fn of_parts(parts: &LoopParts<'_>) -> usize {
        let mut size = LoopSize::default();
        if let Some(test) = parts.test {
            size.visit_expr(test);
        }
        size.visit_block(parts.body);
        if let Some(update) = parts.update {
            size.visit_expr(update);
        }
        size.nodes
    }
}

impl HirVisit for LoopSize {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.nodes = self.nodes.saturating_add(1);
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.nodes = self.nodes.saturating_add(1);
        walk_hir_expr(self, expr);
    }
}
