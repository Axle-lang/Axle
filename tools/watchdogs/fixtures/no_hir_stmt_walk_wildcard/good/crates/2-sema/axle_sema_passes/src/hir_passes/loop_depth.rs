//! Fixture: the two legitimate forms. Must be accepted.
//!
//! A targeted router naming a couple of kinds is not a statement walk — it
//! makes no claim of covering the tree, so falling through is its contract,
//! not an omission. And a pass that genuinely walks rides the visitor, whose
//! `walk_hir_stmt` descent is exhaustive by construction: a new
//! `HirStmtKind` breaks the build there, once, instead of being skipped here.

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirStmt, HirStmtKind};

/// Two if-let arms, one loop kind: a router, not a walk.
fn while_condition(stmt: &HirStmt) -> Option<&HirExpr> {
    if let HirStmtKind::While(w) = &stmt.kind {
        return Some(&w.condition);
    } else if let HirStmtKind::Expression(e) = &stmt.kind {
        return Some(e);
    }
    None
}

struct DepthVisitor {
    depth: u32,
    max: u32,
}

impl<'hir> HirVisit<'hir> for DepthVisitor {
    fn visit_stmt(&mut self, stmt: &'hir HirStmt) {
        let is_loop = matches!(
            &stmt.kind,
            HirStmtKind::While(_)
                | HirStmtKind::DoWhile(_)
                | HirStmtKind::ForLoop(_)
                | HirStmtKind::ForOf(_)
                | HirStmtKind::ForIn(_)
        );
        if is_loop {
            self.depth += 1;
            self.max = self.max.max(self.depth);
        }
        walk_hir_stmt(self, stmt);
        if is_loop {
            self.depth -= 1;
        }
    }
}
