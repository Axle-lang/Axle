//! Fixture: the walk spelled without a `match`. There is no wildcard arm to
//! find, because there is no `match` — falling off the end of the if-let
//! chain is the wildcard, and a `HirStmtKind` added later is skipped just as
//! silently, with no compile error to stop it. Must be rejected.

use axle_hir::{HirStmt, HirStmtKind};

fn loop_depth(stmt: &HirStmt, depth: u32) -> u32 {
    if let HirStmtKind::While(w) = &stmt.kind {
        return body_depth(&w.body, depth + 1);
    } else if let HirStmtKind::DoWhile(d) = &stmt.kind {
        return body_depth(&d.body, depth + 1);
    } else if let HirStmtKind::ForLoop(f) = &stmt.kind {
        return body_depth(&f.body, depth + 1);
    } else if let HirStmtKind::ForOf(f) = &stmt.kind {
        return body_depth(&f.body, depth + 1);
    }
    depth
}
