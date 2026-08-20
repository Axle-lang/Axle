//! Fixture: a full statement walk re-rolled by hand — a `match` on `*.kind`
//! covering every loop variant, outside any `impl HirVisit*`, descending into
//! each body itself instead of delegating to `walk_hir_stmt`.
//!
//! Every arm is enumerated, so the wildcard gate has nothing to say about it;
//! that is the point. The skeleton is duplicated, so the day `axle_hir::visitor`
//! learns to descend somewhere new, this walk does not. Must stay rejected.

use axle_hir::{HirStmt, HirStmtKind};

fn tag_loops(stmt: &mut HirStmt, depth: u32) {
    match &mut stmt.kind {
        HirStmtKind::While(w) => tag_body(&mut w.body, depth + 1),
        HirStmtKind::DoWhile(d) => tag_body(&mut d.body, depth + 1),
        HirStmtKind::ForLoop(f) => tag_body(&mut f.body, depth + 1),
        HirStmtKind::ForOf(f) => tag_body(&mut f.body, depth + 1),
        HirStmtKind::ForIn(f) => tag_body(&mut f.body, depth + 1),
        HirStmtKind::If(i) => tag_body(&mut i.then_block, depth),
        HirStmtKind::Block(b) => tag_body(b, depth),
        HirStmtKind::Expr(_) => {}
        HirStmtKind::Return(_) => {}
    }
}
