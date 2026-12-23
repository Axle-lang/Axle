//! Where a body waits in a place the flat loop-and-dispatch machine cannot
//! resume into: an `await` inside a structured loop, an `await` inside a scope
//! whose cleanup would replay at every suspension, and the entry of a
//! `synchronized` block, whose monitor has no suspend form.
//!
//! The one reading of those shapes. `async_check` turns each refusal into
//! E0721, E0722 or E0767 inside an `async fn`; the frame form reads the first
//! one as the reason a plain function keeps a stack.
//!
//! The frame form also counts as a wait each call a machine would turn into an
//! `await` ([`untransformable_waits_through`]): in a loop or a protected scope
//! that `await` has no state to resume into either. A `spawn`'s own call is no
//! wait of this frame; its arguments are.
//!
//! The walk descends everything the visitor reaches, an `async { }` body
//! included: that body is cut into a machine of its own only after the check,
//! and nothing else refuses its shape. For the frame form this runs the safe
//! way — a refusal found in a nested body keeps a stack the function might not
//! need, never the reverse.
//!
//! Entry: one body, read-only. Exit: the refusals, in walk order.

use axle_diagnostics::Span;
use axle_hir_core::verdict::{ProtectedScope, ShapeBlocker, SuspensionKind};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

/// One wait a machine cannot resume into, and where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapeRefusal {
    /// The suspension, or the `synchronized` statement.
    pub span: Span,
    /// What makes it untransformable.
    pub blocker: ShapeBlocker,
}

/// Every wait in `body` a machine cannot resume into, in walk order. One site
/// can be refused twice: an `await` in a loop inside a `defer`.
pub fn untransformable_waits(body: &HirBlock) -> Vec<ShapeRefusal> {
    untransformable_waits_through(body, &|_| false)
}

/// [`untransformable_waits`], with every expression `call_waits` answers
/// `true` for read as a wait too.
pub fn untransformable_waits_through(
    body: &HirBlock,
    call_waits: &dyn Fn(&HirExpr) -> bool,
) -> Vec<ShapeRefusal> {
    let mut walk = ShapeWalk {
        call_waits,
        loop_depth: 0,
        protected: None,
        refusals: Vec::new(),
    };
    walk_hir_block(&mut walk, body);
    walk.refusals
}

struct ShapeWalk<'w> {
    call_waits: &'w dyn Fn(&HirExpr) -> bool,
    loop_depth: u32,
    /// The innermost protected construct, when inside one.
    protected: Option<ProtectedScope>,
    refusals: Vec<ShapeRefusal>,
}

impl ShapeWalk<'_> {
    fn refuse(&mut self, span: Span, blocker: ShapeBlocker) {
        self.refusals.push(ShapeRefusal { span, blocker });
    }

    /// Walk `stmt` inside `scope`, restoring the outer scope after.
    fn scoped(&mut self, scope: ProtectedScope, stmt: &HirStmt) {
        let outer = self.protected.replace(scope);
        walk_hir_stmt(self, stmt);
        self.protected = outer;
    }
}

impl HirVisit for ShapeWalk<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // `synchronized`, the one such statement, parks while another holder
        // owns the monitor.
        if stmt.suspension_point() == SuspensionKind::LeavesFrame {
            self.refuse(stmt.span, ShapeBlocker::ParksOnAMonitor);
        }
        match &stmt.kind {
            // The loop is the whole statement, not the cycle `LoopParts`
            // describes: the segmenter keeps a loop statement in one arm, so a
            // wait anywhere in it — the `for` init that runs once included —
            // has no state to resume into.
            HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_) => {
                self.loop_depth += 1;
                walk_hir_stmt(self, stmt);
                self.loop_depth -= 1;
            }
            // Each resume re-establishes the catch block. A `finally` (or a
            // resource's `close()`) would replay.
            HirStmtKind::TryCatch(tc) if tc.finally_block.is_none() => walk_hir_stmt(self, stmt),
            HirStmtKind::TryCatch(_) => self.scoped(ProtectedScope::TryFinally, stmt),
            HirStmtKind::Synchronized(_) => self.scoped(ProtectedScope::Synchronized, stmt),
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
        if expr.suspension_point() == SuspensionKind::LeavesFrame || (self.call_waits)(expr) {
            if self.loop_depth > 0 {
                self.refuse(expr.span, ShapeBlocker::AwaitInLoop);
            }
            if let Some(scope) = self.protected {
                self.refuse(expr.span, ShapeBlocker::AwaitInProtectedScope(scope));
            }
        }
        walk_hir_expr(self, expr);
    }
}
