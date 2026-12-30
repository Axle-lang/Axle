//! The expression a statement evaluates exactly once, ahead of anything that
//! follows it — the one place a pass may hang a declaration so it runs in the
//! same order as the statement it precedes.
//!
//! The match names every statement kind, so a kind added later breaks this file
//! and is classified here rather than in each pass that asks.

use crate::expr::HirExpr;
use crate::stmt::{HirLoopMut, HirStmt, HirStmtKind};

impl HirStmt {
    /// The expression this statement evaluates once, before anything that
    /// follows it, so a declaration placed ahead of the statement runs in the
    /// same order.
    ///
    /// A loop condition is absent on purpose: it runs every iteration. `None`
    /// for every statement that holds no such expression.
    pub fn once_evaluated_operand_mut(&mut self) -> Option<&mut HirExpr> {
        match &mut self.kind {
            HirStmtKind::Expression(e) | HirStmtKind::Return(Some(e)) => Some(e),
            HirStmtKind::VariableDecl(d) => d.init.as_mut(),
            HirStmtKind::If(i) => Some(&mut i.condition),
            HirStmtKind::Return(None)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::Defer(_)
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
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => None,
        }
    }

    /// The condition a loop evaluates again at each turn, where
    /// [`Self::once_evaluated_operand_mut`] answers nothing.
    pub fn condition_of_each_turn_mut(&mut self) -> Option<&mut HirExpr> {
        match self.kind.as_loop_mut()? {
            HirLoopMut::While(tested_first) => Some(&mut tested_first.condition),
            HirLoopMut::DoWhile(tested_last) => Some(&mut tested_last.condition),
            HirLoopMut::For(counted) => counted.condition.as_mut(),
            HirLoopMut::ForOf(_) => None,
        }
    }
}
