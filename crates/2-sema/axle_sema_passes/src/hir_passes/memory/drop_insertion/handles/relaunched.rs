//! The launch handles whose displaced task a relaunch cancels.
//!
//! `g = spawn b();` loses the only name of the task `g` held before. Cancelling
//! the displaced handle is sound when no other name may still await it: every
//! write of the local is a launch, and every read is the operand of an `await`,
//! which consumes the handle and leaves a cancel nothing to find.
//!
//! Any other read (a copy, a store, an argument, a capture) may have given the
//! handle a second owner, and the local is left alone: the direction that leaks,
//! never the one that cancels a task another owner awaits.
//!
//! Entry: one user function, read-only. Exit: the scalar `Future<T>` locals a
//! relaunch may cancel first.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::abandoned::HandleMove;

/// What a scan of one body found about the locals it launches into.
#[derive(Default)]
pub(super) struct RelaunchScan {
    /// Future locals declared from a launch.
    launched: HashSet<LocalId>,
    /// Locals a later launch overwrites.
    relaunched: HashSet<LocalId>,
    /// Locals read other than by an `await`, or written other than by a launch.
    named_elsewhere: HashSet<LocalId>,
}

impl RelaunchScan {
    /// The handles of `f` a relaunch may cancel before it overwrites them.
    pub(super) fn solely_owned_handles(f: &HirFunction) -> HashSet<LocalId> {
        let mut scan = Self::default();
        scan.visit_block(&f.body);
        scan.relaunched
            .into_iter()
            .filter(|local| scan.launched.contains(local))
            .filter(|local| !scan.named_elsewhere.contains(local))
            .collect()
    }

    /// Visit the operand of an `await`: a bare local there is consumed, so it is
    /// no second name of the handle.
    fn visit_awaited(&mut self, future: &HirExpr) {
        if !matches!(future.kind, HirExprKind::Local(_)) {
            self.visit_expr(future);
        }
    }
}

impl HirVisit for RelaunchScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let from_a_launch = decl.init.as_ref().is_some_and(HirExpr::is_launch);
            if decl.ty.is_future_handle() && from_a_launch {
                self.launched.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(local) = expr.local_overwritten_by_launch() {
            self.relaunched.insert(local);
            walk_hir_expr(self, expr);
            return;
        }
        match &expr.kind {
            HirExprKind::Local(local) => {
                self.named_elsewhere.insert(*local);
            }
            HirExprKind::Assign(assign) => {
                if let HirLValue::Local(local) = &assign.target {
                    self.named_elsewhere.insert(*local);
                }
                walk_hir_expr(self, expr);
            }
            HirExprKind::Await(awaited) => self.visit_awaited(&awaited.future),
            HirExprKind::AwaitTimeout(bounded) => {
                self.visit_awaited(&bounded.future);
                self.visit_expr(&bounded.millis);
            }
            _ => walk_hir_expr(self, expr),
        }
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(local) = source {
            self.named_elsewhere.insert(*local);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::LocalId;

    use axle_hir::expr::HirExprKind;
    use axle_hir::stmt::{HirStmt, HirStmtKind};
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};

    use crate::tests;

    /// The locals whose handle a body cancels.
    #[derive(Default)]
    struct Cancelled {
        locals: Vec<LocalId>,
    }

    impl HirVisit for Cancelled {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::CancelFutureHandle { handle } = &stmt.kind {
                if let HirExprKind::Local(local) = handle.kind {
                    self.locals.push(local);
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }

    /// Whether a relaunch in `body` cancels the handle it displaces: the pass
    /// saves that handle in a local of its own, which the source never names.
    fn cancels_the_displaced_handle(body: &str) -> bool {
        let program = tests::analyze_code_uninlined(&format!(
            "fn work() : i32 {{ return 41; }}
fn keep(f : Future<i32>) : i32 {{ return await f; }}
fn subject() : i32 {{ {body} }}
fn main() : i32 {{ return 0; }}
"
        ));
        let subject = program
            .functions
            .iter()
            .find(|f| f.name == "subject")
            .expect("the fixture declares `subject`");
        let mut cancelled = Cancelled::default();
        cancelled.visit_block(&subject.body);
        subject
            .locals
            .iter()
            .filter(|local| cancelled.locals.contains(&local.id))
            .any(|local| !["g", "h"].contains(&local.name.as_str()))
    }

    #[test]
    fn test_relaunch_of_a_handle_never_read_or_only_awaited_cancels_the_old_one() {
        assert!(cancels_the_displaced_handle(
            "var g : Future<i32> = spawn work(); g = spawn work(); return 0;"
        ));
        assert!(cancels_the_displaced_handle(
            "var g : Future<i32> = spawn work(); g = spawn work(); return await g;"
        ));
    }

    #[test]
    fn test_relaunch_of_a_handle_with_a_second_name_cancels_nothing() {
        assert!(!cancels_the_displaced_handle(
            "var g : Future<i32> = spawn work(); let h : Future<i32> = g; \
             g = spawn work(); return await h + await g;"
        ));
        assert!(!cancels_the_displaced_handle(
            "var g : Future<i32> = spawn work(); let r : i32 = keep(g); \
             g = spawn work(); return r + await g;"
        ));
    }

    #[test]
    fn test_launch_nothing_overwrites_cancels_no_displaced_handle() {
        assert!(!cancels_the_displaced_handle(
            "let g : Future<i32> = spawn work(); return 0;"
        ));
    }
}
