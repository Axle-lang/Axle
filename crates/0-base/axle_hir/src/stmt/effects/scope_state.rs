//! Which statements leave scope state behind.
//!
//! Entry: a statement kind. Exit: whether the block holding it owns something
//! whose lifetime ends with the block, which decides if an `unsafe { }` block
//! can be flattened into its parent without moving a teardown.

use crate::stmt::HirStmtKind;

impl HirStmtKind {
    /// Whether the statement leaves something behind whose lifetime ends with the
    /// block that holds it: a binding, or a deferred action.
    ///
    /// Every kind is named, so a statement kind added later has to say which it
    /// is: one that silently counted as "owns nothing" would let an `unsafe` block
    /// holding it be flattened into its parent, moving the teardown.
    pub fn owns_scope_state(&self) -> bool {
        match self {
            HirStmtKind::VariableDecl(_) | HirStmtKind::Defer(_) => true,
            HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => false,
        }
    }
}
