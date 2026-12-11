//! Fixture: the originally-covered shape — a full statement walk closed by a
//! wildcard arm. A `HirStmtKind` added later falls into `_` and is silently
//! skipped. Must stay rejected.

use axle_hir::{HirStmt, HirStmtKind};

fn loop_depth(stmt: &HirStmt, depth: u32) -> u32 {
    match &stmt.kind {
        HirStmtKind::While(w) => body_depth(&w.body, depth + 1),
        HirStmtKind::DoWhile(d) => body_depth(&d.body, depth + 1),
        HirStmtKind::ForLoop(f) => body_depth(&f.body, depth + 1),
        HirStmtKind::ForOf(f) => body_depth(&f.body, depth + 1),
        HirStmtKind::ForIn(f) => body_depth(&f.body, depth + 1),
        _ => depth,
    }
}
