//! What a form does to the **frame** that runs it, for expressions and for
//! statements alike.
//!
//! A frame is the native stack slice a body is executing on: `await` gives it
//! up and takes it back, `spawn` hands the callee a frame of its own,
//! `async { }` is a body none of which runs here, and `synchronized` parks it
//! while another holder owns the monitor.
//!
//! Both classifications are **exhaustive over their kind**, so a new form
//! breaks this file until it is classified rather than silently reading as
//! non-parking — which would lose the frame-suspension fact
//! `axle_hir_facts::call::suspending` derives from these two, and the E0767
//! raised on it.

use crate::expr::{HirExpr, HirExprKind};
use crate::stmt::{HirStmt, HirStmtKind};

/// What one expression form does to the frame evaluating it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuspensionKind {
    /// The body gives its native frame up and takes it back: `await`, and
    /// `await … timeout(ms)`. The one statement here is `synchronized`,
    /// whose frame parks until the monitor's current holder leaves.
    LeavesFrame,
    /// The form mints a frame of its **own**: `spawn`. Its arguments are
    /// still evaluated on this frame.
    OwnsItsOwnFrame,
    /// The form is a body of its own, none of which runs on this frame:
    /// `async { }`.
    IsAnotherBody,
    /// The form does not touch the frame.
    DoesNotSuspend,
}

impl HirExpr {
    /// `LeavesFrame` holds for the two consuming forms of a handle and for
    /// neither of the peeking ones — `HandleIsDone` (the async-lowering
    /// re-entry guard) and `t.isAlive()` answer from the task table without
    /// giving the frame up.
    ///
    /// The classification is of the *form*: an `await` in a `spawn`ed target
    /// belongs to that frame, so "does this body await on its own frame" must
    /// descend through a `spawn`'s arguments and treat its target as one body.
    pub fn suspension_point(&self) -> SuspensionKind {
        match &self.kind {
            HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) => SuspensionKind::LeavesFrame,
            HirExprKind::Spawn(_) => SuspensionKind::OwnsItsOwnFrame,
            HirExprKind::AsyncBlock(_) => SuspensionKind::IsAnotherBody,

            // `CoroCreate` / `JoinCreate` register a machine without running
            // it; `HandleIsDone` / `HandleIsAlive` only probe the task table.
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => SuspensionKind::DoesNotSuspend,
        }
    }
}

impl HirStmt {
    /// One statement form parks its frame: `synchronized`. Every other form is
    /// a container, a transfer or a cleanup, whose contents the asking walk
    /// descends into. `IsAnotherBody` and `OwnsItsOwnFrame` are
    /// expression-only.
    pub fn suspension_point(&self) -> SuspensionKind {
        match &self.kind {
            HirStmtKind::Synchronized(_) => SuspensionKind::LeavesFrame,

            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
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
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => SuspensionKind::DoesNotSuspend,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expr::{HirAwait, HirAwaitTimeout, HirSpawn, UnwindEdge};
    use crate::ids::{HirNodeId, LocalId};
    use crate::stmt::HirSynchronizedStmt;
    use crate::verdict::MonitorExclusion;
    use axle_diagnostics::Span;

    fn await_expr() -> HirExpr {
        let future = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            crate::ty::HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            crate::ty::HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(future),
                unwind: UnwindEdge::default(),
            }),
        )
    }

    fn timeout_expr() -> HirExpr {
        let future = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            crate::ty::HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            crate::ty::HirType::I32,
            HirExprKind::AwaitTimeout(HirAwaitTimeout {
                future: Box::new(future),
                millis: Box::new(HirExpr::new(
                    HirNodeId::new(4),
                    Span::dummy(),
                    crate::ty::HirType::I64,
                    HirExprKind::IntLiteral(1000),
                )),
                unwind: UnwindEdge::default(),
            }),
        )
    }

    #[test]
    fn test_suspension_point_classifies_await_and_timeout() {
        assert_eq!(await_expr().suspension_point(), SuspensionKind::LeavesFrame);
        assert_eq!(
            timeout_expr().suspension_point(),
            SuspensionKind::LeavesFrame,
            "`.timeout(ms)` IS the await-with-deadline — the frame goes with it"
        );
    }

    #[test]
    fn test_suspension_point_of_a_spawn_owns_its_own_frame() {
        let target = HirExpr::new(
            HirNodeId::new(5),
            Span::dummy(),
            crate::ty::HirType::Unit,
            HirExprKind::Error,
        );
        let spawn = HirExpr::new(
            HirNodeId::new(6),
            Span::dummy(),
            crate::ty::HirType::Unit,
            HirExprKind::Spawn(HirSpawn::task(Box::new(target))),
        );
        assert_eq!(
            spawn.suspension_point(),
            SuspensionKind::OwnsItsOwnFrame,
            "the spawned body gets its own frame; this one keeps the frame it has"
        );
    }

    #[test]
    fn test_suspension_point_of_an_async_block_is_another_body() {
        let block = HirExpr::new(
            HirNodeId::new(10),
            Span::dummy(),
            crate::ty::HirType::Unit,
            HirExprKind::AsyncBlock(Box::new(crate::HirBlock::empty(Span::dummy()))),
        );
        assert_eq!(
            block.suspension_point(),
            SuspensionKind::IsAnotherBody,
            "an `async {{}}` runs none of its body on the frame that builds it"
        );
    }

    #[test]
    fn test_suspension_point_of_a_prefetch_is_does_not_suspend() {
        let place = HirExpr::new(
            HirNodeId::new(7),
            Span::dummy(),
            crate::ty::HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        let prefetch = HirExpr::new(
            HirNodeId::new(8),
            Span::dummy(),
            crate::ty::HirType::Unit,
            HirExprKind::Prefetch(Box::new(place)),
        );
        assert_eq!(prefetch.suspension_point(), SuspensionKind::DoesNotSuspend);
        assert_eq!(
            HirExpr::error(HirNodeId::new(9), Span::dummy(), crate::ty::HirType::Unit)
                .suspension_point(),
            SuspensionKind::DoesNotSuspend
        );
    }

    #[test]
    fn test_stmt_suspension_point_of_a_synchronized_block_leaves_the_frame() {
        let stmt = HirStmt::new(
            HirStmtKind::Synchronized(HirSynchronizedStmt {
                lock: await_expr(),
                body: crate::HirBlock::empty(Span::dummy()),
                exclusion: MonitorExclusion::default(),
            }),
            Span::dummy(),
        );
        assert_eq!(
            stmt.suspension_point(),
            SuspensionKind::LeavesFrame,
            "the monitor's holder parks this frame until it is handed over"
        );
    }

    #[test]
    fn test_stmt_suspension_point_of_a_defer_does_not_suspend() {
        let stmt = HirStmt::new(
            HirStmtKind::Defer(Box::new(HirStmt::new(HirStmtKind::Break, Span::dummy()))),
            Span::dummy(),
        );
        assert_eq!(
            stmt.suspension_point(),
            SuspensionKind::DoesNotSuspend,
            "a container is classified on its own form; the walk descends into it"
        );
    }
}
