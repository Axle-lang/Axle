//! Nested-loop detector — used to cap unroll on small-trip outer
//! loops whose body holds an inner loop. Moved from
//! `axle_codegen::hir_codegen::loops::auto_hint::nested`.

use axle_hir::{HirBlock, HirStmt, HirStmtKind};

/// `true` when `body` contains any nested loop.
pub(super) fn contains_heavy_inner_loop(body: &HirBlock) -> bool {
    fn block(b: &HirBlock) -> bool {
        b.stmts.iter().any(stmt)
    }
    fn stmt(s: &HirStmt) -> bool {
        match &s.kind {
            HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::ForIn(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_) => true,
            HirStmtKind::If(i) => {
                block(&i.then_block)
                    || i.else_block.as_ref().map(block).unwrap_or(false)
                    || i.else_if.as_deref().map(stmt).unwrap_or(false)
            }
            HirStmtKind::Block(b) => block(b),
            // Variants this detector treats as not carrying a heavy
            // inner loop. Enumerated explicitly (no wildcard) so a
            // new `HirStmtKind` forces a decision here.
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Switch(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::TryResources(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Unset(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => false,
        }
    }
    block(body)
}
