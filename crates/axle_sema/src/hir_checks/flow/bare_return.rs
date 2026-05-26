//! **E0009 missing return value** — a bare `return;` in a non-void
//! function.
//!
//! Only invoked from `check::run` for functions whose declared return
//! type is non-Unit. The visitor walks every `return` statement and
//! flags the ones with no expression.

use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirFunction, HirStmt, HirStmtKind};

/// Walk one function body and emit E0009 for every `return;` whose
/// surrounding function expects a value.
pub(super) fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    BareReturnChecker { errors }.visit_block(&f.body);
}

struct BareReturnChecker<'a> {
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for BareReturnChecker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::Return(None)) {
            self.errors
                .push(SemanticError::missing_return_value(stmt.span));
        }
        walk_hir_stmt(self, stmt);
    }
}
