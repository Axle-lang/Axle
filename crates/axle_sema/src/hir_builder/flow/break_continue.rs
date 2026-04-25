//! **E0008 / E0013** `break` / `continue` outside a loop or `switch`.
//!
//! Walks the function body with a depth counter that increments on
//! each loop / switch scope. A `break` or `continue` encountered at
//! depth 0 fires the diagnostic. Switch bodies count as loop-like
//! since `break` inside a case targets the switch, not an enclosing
//! loop.

use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};
use axle_hir::{HirFunction, HirStmt, HirStmtKind};

/// Walk one function body and emit E0008 / E0013 for every stray
/// `break` / `continue`.
pub fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    BreakContinueChecker {
        loop_depth: 0,
        errors,
    }
    .visit_block(&f.body);
}

struct BreakContinueChecker<'a> {
    loop_depth: u32,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for BreakContinueChecker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Break if self.loop_depth == 0 => {
                self.errors
                    .push(SemanticError::break_outside_loop(stmt.span));
            }
            HirStmtKind::Continue if self.loop_depth == 0 => {
                self.errors
                    .push(SemanticError::continue_outside_loop(stmt.span));
            }
            // Bump depth inside loop bodies so nested break/continue
            // resolve against the innermost loop.
            HirStmtKind::While(w) => {
                self.loop_depth += 1;
                walk_hir_block(self, &w.body);
                self.loop_depth -= 1;
                return;
            }
            HirStmtKind::DoWhile(dw) => {
                self.loop_depth += 1;
                walk_hir_block(self, &dw.body);
                self.loop_depth -= 1;
                return;
            }
            HirStmtKind::ForLoop(fl) => {
                // for init / cond / update run *around* the body; their
                // break/continue would belong to an enclosing loop.
                if let Some(init) = &fl.init {
                    self.visit_stmt(init);
                }
                self.loop_depth += 1;
                walk_hir_block(self, &fl.body);
                self.loop_depth -= 1;
                return;
            }
            HirStmtKind::ForOf(fo) => {
                self.loop_depth += 1;
                walk_hir_block(self, &fo.body);
                self.loop_depth -= 1;
                return;
            }
            HirStmtKind::ForIn(fi) => {
                self.loop_depth += 1;
                walk_hir_block(self, &fi.body);
                self.loop_depth -= 1;
                return;
            }
            HirStmtKind::Switch(sw) => {
                // `break` inside a switch case targets the switch, not an
                // enclosing loop — treat switch bodies as loop-like scopes.
                self.loop_depth += 1;
                for c in &sw.cases {
                    walk_hir_block(self, &c.body);
                }
                if let Some(d) = &sw.default {
                    walk_hir_block(self, d);
                }
                self.loop_depth -= 1;
                return;
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
}
