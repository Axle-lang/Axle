//! Fixture: the same coverage, delegating descent. The `match` names the loop
//! variants it genuinely cares about and hands every other case back to
//! `walk_hir_stmt_mut`, so `axle_hir::visitor` stays the single source of
//! descent. Must stay accepted.

use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{HirStmt, HirStmtKind};

fn tag_loops(stmt: &mut HirStmt, depth: u32) {
    match &mut stmt.kind {
        HirStmtKind::While(w) => tag_body(&mut w.body, depth + 1),
        HirStmtKind::DoWhile(d) => tag_body(&mut d.body, depth + 1),
        HirStmtKind::ForLoop(f) => tag_body(&mut f.body, depth + 1),
        HirStmtKind::ForOf(f) => tag_body(&mut f.body, depth + 1),
        HirStmtKind::ForIn(f) => tag_body(&mut f.body, depth + 1),
        other => walk_hir_stmt_mut(&mut Tagger { depth }, other),
    }
}
