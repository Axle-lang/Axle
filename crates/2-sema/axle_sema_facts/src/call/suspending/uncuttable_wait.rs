//! The first wait of a body that a machine cannot be cut at: inside a loop, or
//! inside a scope whose cleanup would replay at every suspension; at the entry
//! of a `synchronized` block, whose monitor has no suspend form; or behind a
//! call no `await` can stand in for.
//!
//! A `spawn`'s own call runs on the task's frame, so it is no wait of this one;
//! its arguments are.
//!
//! Entry: one body, read-only. Exit: the reason its frame keeps a stack.

use axle_hir_core::verdict::{ProtectedScope, ShapeBlocker, StackReason, SuspensionKind};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use crate::call::from_hir::TraitPolicy;

use super::{SiteWait, SuspendingFrames};

impl SuspendingFrames {
    /// The first wait of `body`, in walk order, a machine cannot be cut at.
    pub(super) fn first_uncuttable_wait(
        &self,
        program: &HirProgram,
        traits: TraitPolicy<'_>,
        body: &HirBlock,
    ) -> Option<StackReason> {
        let mut walk = UncuttableWait {
            frames: self,
            program,
            traits,
            loops_open: 0,
            protected: None,
            first: None,
        };
        walk_hir_block(&mut walk, body);
        walk.first
    }
}

struct UncuttableWait<'a> {
    frames: &'a SuspendingFrames,
    program: &'a HirProgram,
    traits: TraitPolicy<'a>,
    loops_open: u32,
    /// The innermost protected construct, when inside one.
    protected: Option<ProtectedScope>,
    first: Option<StackReason>,
}

impl UncuttableWait<'_> {
    /// Walk `stmt` inside `scope`, restoring the outer scope after.
    fn scoped(&mut self, scope: ProtectedScope, stmt: &HirStmt) {
        let outer = self.protected.replace(scope);
        walk_hir_stmt(self, stmt);
        self.protected = outer;
    }

    /// Why a machine cannot resume into an `await` written at the point being
    /// walked.
    fn shape_here(&self) -> Option<ShapeBlocker> {
        match (self.loops_open, self.protected) {
            (0, scope) => scope.map(ShapeBlocker::AwaitInProtectedScope),
            (_, _) => Some(ShapeBlocker::AwaitInLoop),
        }
    }

    /// Keep `reason` unless an earlier wait already gave one.
    fn note(&mut self, reason: Option<StackReason>) {
        self.first = self.first.or(reason);
    }

    /// Why `site` keeps its frame on a stack. A callee that needs one is not
    /// asked here: that reason climbs the caller edges.
    fn reason_at(&self, site: SiteWait) -> Option<StackReason> {
        match site {
            SiteWait::Machine(_) | SiteWait::Twin(_) => {
                self.shape_here().map(StackReason::UntransformableShape)
            }
            SiteWait::Unawaitable(call) => Some(StackReason::WaitsThroughAnUnawaitableCall(call)),
            SiteWait::Nothing | SiteWait::NeedsAStack(_) => None,
        }
    }
}

impl HirVisit for UncuttableWait<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.note(self.reason_at(self.frames.statement_wait(stmt)));
        match &stmt.kind {
            // The loop is the whole statement, not the cycle `LoopParts`
            // describes: the segmenter keeps a loop statement in one arm, so a
            // wait anywhere in it — the `for` init that runs once included —
            // has no state to resume into.
            HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_) => {
                self.loops_open += 1;
                walk_hir_stmt(self, stmt);
                self.loops_open -= 1;
            }
            // Each resume re-establishes the catch block. A `finally` (or a
            // resource's `close()`) would replay.
            HirStmtKind::TryCatch(tc) if tc.finally_block.is_none() => walk_hir_stmt(self, stmt),
            HirStmtKind::TryCatch(_) => self.scoped(ProtectedScope::TryFinally, stmt),
            HirStmtKind::Synchronized(_) => {
                self.note(Some(StackReason::UntransformableShape(
                    ShapeBlocker::ParksOnAMonitor,
                )));
                self.scoped(ProtectedScope::Synchronized, stmt);
            }
            HirStmtKind::Defer(_) => self.scoped(ProtectedScope::Defer, stmt),
            HirStmtKind::SuperCall(_)
            | HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::If(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::Error => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(spawn) = &expr.kind {
            for arg in spawn.launch_args() {
                self.visit_expr(arg);
            }
            return;
        }
        if expr.suspension_point() == SuspensionKind::LeavesFrame {
            self.note(self.shape_here().map(StackReason::UntransformableShape));
        }
        let site = self.frames.expression_wait(self.program, self.traits, expr);
        self.note(self.reason_at(site));
        walk_hir_expr(self, expr);
    }
}
