//! What a form does to the **frame** that runs it, for expressions and for
//! statements alike.
//!
//! A frame is the native stack slice a body is executing on: `await` gives it
//! up and takes it back, `spawn` hands the callee a frame of its own, and
//! `synchronized` parks it while another holder owns the monitor.
//!
//! Both classifications are **exhaustive over their kind**, so a new form
//! breaks this file until it is classified rather than silently reading as
//! non-parking — which would lose the frame-suspension fact
//! `axle_sema_facts::call::suspending` derives from these two, and the frame form
//! read off it.

use axle_hir_core::verdict::SuspensionKind;

use crate::expr::{HirExpr, HirExprKind, HirMatch};
use crate::query::Probe;
use crate::stmt::{HirStmt, HirStmtKind};

impl HirExpr {
    /// `LeavesFrame` holds for the two consuming forms of a handle and for
    /// neither of the peeking ones — `HandleIsDone` (the machine-lowering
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

            // `CoroCreate` runs the callee's first segment as a machine of its
            // own and returns; `JoinCreate` registers one without running it;
            // `HandleIsDone` / `HandleIsAlive` only probe the task table.
            // None gives the calling frame up.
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
            | HirExprKind::NewArray(_)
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
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => SuspensionKind::DoesNotSuspend,
        }
    }
}

impl HirExpr {
    /// Whether this expression, on its own, gives its frame up: an `await`, with
    /// a deadline or without.
    pub fn leaves_frame(&self) -> bool {
        self.suspension_point() == SuspensionKind::LeavesFrame
    }

    /// Whether an `await` is written anywhere in this expression, itself
    /// included.
    pub fn holds_an_await(&self) -> bool {
        self.any_expr(|e| Probe::found_when(e.leaves_frame()))
    }

    /// Whether this is a choice that awaits in a part it may not run, or a block
    /// used as a value that awaits anywhere.
    ///
    /// Every other kind runs all its operands, so an `await` in one can be taken
    /// ahead of it; here that would run the wait on every path.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn awaits_in_a_branch(&self) -> bool {
        match &self.kind {
            HirExprKind::Ternary(c) => c.then_expr.holds_an_await() || c.else_expr.holds_an_await(),
            HirExprKind::LogicBinary(b) => b.rhs.holds_an_await(),
            HirExprKind::NullCoalesce(n) => n.rhs.holds_an_await(),
            HirExprKind::Match(m) => m.awaits_in_an_arm(),
            HirExprKind::Block(b) => {
                b.stmts.iter().any(HirStmt::holds_an_await)
                    || b.result.as_deref().is_some_and(HirExpr::holds_an_await)
            }
            _ => false,
        }
    }
}

impl HirMatch {
    /// Whether an arm awaits, and no guard does: a guard runs while the arm is
    /// being picked, where no statement can stand.
    fn awaits_in_an_arm(&self) -> bool {
        let mut guards = self.arms.iter().filter_map(|arm| arm.guard.as_ref());
        let a_guard_awaits = guards.any(HirExpr::holds_an_await);
        !a_guard_awaits && self.arms.iter().any(|arm| arm.body.holds_an_await())
    }
}

impl HirStmt {
    /// Whether an `await` is written anywhere in this statement.
    pub fn holds_an_await(&self) -> bool {
        self.any_expr(|e| Probe::found_when(e.leaves_frame()))
    }

    /// One statement form parks its frame: `synchronized`. Every other form is
    /// a container, a transfer or a cleanup, whose contents the asking walk
    /// descends into. `OwnsItsOwnFrame` is expression-only.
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
            | HirStmtKind::LeaveTry(_)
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
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ops::LogicOp;
    use axle_hir_core::verdict::MonitorExclusion;

    use super::*;
    use crate::expr::{
        HirAwait, HirAwaitTimeout, HirConditional, HirLogicBinary, HirMatchArm, HirNullCoalesce,
        HirSpawn, UnwindEdge,
    };
    use crate::pattern::HirPattern;
    use crate::stmt::{HirBlock, HirSynchronizedStmt};

    fn await_expr() -> HirExpr {
        let future = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            axle_hir_core::ty::HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            axle_hir_core::ty::HirType::I32,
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
            axle_hir_core::ty::HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            axle_hir_core::ty::HirType::I32,
            HirExprKind::AwaitTimeout(HirAwaitTimeout {
                future: Box::new(future),
                deadline: Box::new(HirExpr::new(
                    HirNodeId::new(4),
                    Span::dummy(),
                    axle_hir_core::ty::HirType::I64,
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
            "`await h.timeout(ms)` is the await-with-deadline — the frame goes with it"
        );
    }

    #[test]
    fn test_suspension_point_of_a_spawn_owns_its_own_frame() {
        let target = HirExpr::new(
            HirNodeId::new(5),
            Span::dummy(),
            axle_hir_core::ty::HirType::Unit,
            HirExprKind::Error,
        );
        let spawn = HirExpr::new(
            HirNodeId::new(6),
            Span::dummy(),
            axle_hir_core::ty::HirType::Unit,
            HirExprKind::Spawn(HirSpawn::task(Box::new(target))),
        );
        assert_eq!(
            spawn.suspension_point(),
            SuspensionKind::OwnsItsOwnFrame,
            "the spawned body gets its own frame; this one keeps the frame it has"
        );
    }

    #[test]
    fn test_suspension_point_of_a_prefetch_is_does_not_suspend() {
        let place = HirExpr::new(
            HirNodeId::new(7),
            Span::dummy(),
            axle_hir_core::ty::HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        let prefetch = HirExpr::new(
            HirNodeId::new(8),
            Span::dummy(),
            axle_hir_core::ty::HirType::Unit,
            HirExprKind::Prefetch(Box::new(place)),
        );
        assert_eq!(prefetch.suspension_point(), SuspensionKind::DoesNotSuspend);
        assert_eq!(
            HirExpr::error(
                HirNodeId::new(9),
                Span::dummy(),
                axle_hir_core::ty::HirType::Unit
            )
            .suspension_point(),
            SuspensionKind::DoesNotSuspend
        );
    }

    #[test]
    fn test_stmt_suspension_point_of_a_synchronized_block_leaves_the_frame() {
        let stmt = HirStmt::new(
            HirStmtKind::Synchronized(HirSynchronizedStmt {
                lock: await_expr(),
                body: crate::stmt::HirBlock::empty(Span::dummy()),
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

    fn read() -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(0)))
    }

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(9),
            Span::dummy(),
            axle_hir_core::ty::HirType::I32,
            kind,
        )
    }

    fn ternary(cond: HirExpr, then_expr: HirExpr, else_expr: HirExpr) -> HirExpr {
        expr(HirExprKind::Ternary(HirConditional {
            cond: Box::new(cond),
            then_expr: Box::new(then_expr),
            else_expr: Box::new(else_expr),
        }))
    }

    fn logic(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        expr(HirExprKind::LogicBinary(HirLogicBinary {
            op: LogicOp::And,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }))
    }

    fn coalesce(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        expr(HirExprKind::NullCoalesce(HirNullCoalesce {
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            branchless: false,
        }))
    }

    fn match_of(scrutinee: HirExpr, guard: Option<HirExpr>, body: HirExpr) -> HirExpr {
        expr(HirExprKind::Match(HirMatch {
            scrutinee: Box::new(scrutinee),
            arms: vec![HirMatchArm {
                pattern: HirPattern::Wildcard,
                guard,
                body,
                span: Span::dummy(),
            }],
        }))
    }

    fn block(stmts: Vec<HirStmt>, result: Option<HirExpr>) -> HirExpr {
        let mut block = HirBlock::new(stmts, Span::dummy());
        block.result = result.map(Box::new);
        expr(HirExprKind::Block(Box::new(block)))
    }

    fn statement(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    #[test]
    fn test_awaits_in_a_branch_sees_every_part_a_choice_may_skip() {
        for (what, choice) in [
            ("then", ternary(read(), await_expr(), read())),
            ("else", ternary(read(), read(), timeout_expr())),
            ("right of `&&`", logic(read(), await_expr())),
            ("right of `??`", coalesce(read(), await_expr())),
            ("arm", match_of(read(), None, await_expr())),
            (
                "block statement",
                block(vec![statement(await_expr())], None),
            ),
            ("block tail", block(Vec::new(), Some(await_expr()))),
            (
                "nested",
                ternary(read(), logic(read(), await_expr()), read()),
            ),
        ] {
            assert!(choice.awaits_in_a_branch(), "{what}");
        }
    }

    /// What a choice always runs is an operand, taken ahead of it.
    #[test]
    fn test_awaits_in_a_branch_ignores_the_part_that_always_runs() {
        for (what, choice) in [
            ("condition", ternary(await_expr(), read(), read())),
            ("left of `&&`", logic(await_expr(), read())),
            ("left of `??`", coalesce(await_expr(), read())),
            ("scrutinee", match_of(await_expr(), None, read())),
            ("the await itself", await_expr()),
        ] {
            assert!(!choice.awaits_in_a_branch(), "{what}");
            assert!(choice.holds_an_await(), "{what}");
        }
    }

    #[test]
    fn test_awaits_in_a_branch_of_a_match_whose_guard_awaits_is_false() {
        let choice = match_of(read(), Some(await_expr()), await_expr());
        assert!(!choice.awaits_in_a_branch());
    }

    #[test]
    fn test_holds_an_await_of_a_statement_reads_its_whole_subtree() {
        let deep = ternary(read(), read(), await_expr());
        assert!(statement(deep).holds_an_await());
        assert!(!statement(read()).holds_an_await());
    }
}
