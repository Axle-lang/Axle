//! Fixture: an exhaustive one-level classifier names every loop variant to
//! discard it; it binds no body and descends into nothing, so it is not a walk.

fn release_kind(stmt: &HirStmt) -> Option<Kind> {
    match &stmt.kind {
        HirStmtKind::StringFree(operand) => Some(Kind::String),
        HirStmtKind::While(_)
        | HirStmtKind::DoWhile(_)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::ForIn(_)
        | HirStmtKind::Break => None,
    }
}
