//! The hooks that feed `EarlyExits` while the scan walks the body.
//!
//! Role: one place says which statement shapes run a spine whose moves an
//! earlier `return`, `throw`, `break` or `continue` can skip, so the visitor
//! calls one hook per statement and per block tail. Order is the contract: a
//! statement's own spine is noted before the statement itself can mark an exit
//! as walked, so a `return f(x)` does not count `x` as moved *after* that exit.

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};

use super::Scan;

impl Scan<'_> {
    /// Note the spine moves of `stmt`'s value, then the exit `stmt` itself is.
    pub(super) fn note_exits_of_statement(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            self.early_exits.note_spine_moves(self.doors, expr);
        }
        if let HirStmtKind::VariableDecl(HirVariableDecl {
            init: Some(init), ..
        }) = &stmt.kind
        {
            self.early_exits.note_spine_moves(self.doors, init);
        }
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.early_exits.note_spine_moves(self.doors, value);
        }
        self.early_exits.note_statement(&stmt.kind);
    }

    /// Note the spine moves of a block's tail, asked after its statements since
    /// it runs after them.
    pub(super) fn note_exits_of_block_result(&mut self, result: &HirExpr) {
        self.early_exits.note_spine_moves(self.doors, result);
    }
}
