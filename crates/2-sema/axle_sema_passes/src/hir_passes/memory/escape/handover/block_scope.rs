//! Whether the block a launch sits in may run again, read by the last-use rules
//! (`last_use`) and by the walks that answer them (`appearances`).

use axle_hir::stmt::{HirStmt, HirStmtKind};

/// Whether the block a launch sits in runs at most once per call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlockScope {
    /// No enclosing loop: the launch runs once, or not at all.
    Once,
    /// Inside a loop or a deferred statement: the launch may run again.
    Repeating,
}

impl BlockScope {
    /// The scope of the blocks nested in `stmt`, itself in `self`.
    pub(super) fn within(self, stmt: &HirStmt) -> Self {
        let runs_again =
            stmt.kind.as_loop().is_some() || matches!(stmt.kind, HirStmtKind::Defer(_));
        match runs_again {
            true => Self::Repeating,
            false => self,
        }
    }
}
