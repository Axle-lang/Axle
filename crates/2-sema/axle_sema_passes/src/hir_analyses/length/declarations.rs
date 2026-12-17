//! The one walk over a body's `let`s that the length analyses share.
//!
//! [`len_source`](super::len_source) and [`field_len`](super::field_len) both
//! ask which locals a declaration gives an element count, and they disagree on
//! what a count is: the first reads the buffers a declaration fixes by itself (a
//! frame slot, an array literal), the second any allocation whose count folds to
//! a constant. The rule is the caller's closure; the walk and its order are
//! written here once.
//!
//! Entry: a body. Exit: the closure has seen every `let`, in source order,
//! nested blocks included.

use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

/// Hands every `let` of `body` to `rule`.
pub(super) fn for_each_declaration(body: &HirBlock, rule: impl FnMut(&HirVariableDecl)) {
    Walk { rule }.visit_block(body);
}

/// The visitor behind [`for_each_declaration`].
struct Walk<R> {
    rule: R,
}

impl<R: FnMut(&HirVariableDecl)> HirVisit for Walk<R> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            (self.rule)(decl);
        }
        walk_hir_stmt(self, stmt);
    }
}
