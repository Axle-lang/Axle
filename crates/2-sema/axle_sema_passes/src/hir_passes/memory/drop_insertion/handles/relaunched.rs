//! The launch handles whose displaced task a later store cancels.
//!
//! `g = spawn b();` and `g = other;` both lose the only name of the task `g` held.
//! Cancelling the displaced handle is sound when no other name may still await it: the
//! local held a handle of its own, and every read of it is the operand of an `await`,
//! which consumes the handle and leaves a cancel nothing to find.
//!
//! ```text
//!  var g = spawn a();
//!  g = spawn b();     // cancels a, and g holds a task of its own again
//!  g = other;         // cancels b, and g names a task `other` holds too:
//!                     // no later store may cancel what g holds
//! ```
//!
//! So a copy is followed only when it is the one overwrite of its local, reached once.
//!
//! Any other read (a copy, a store, an argument, a capture) may have given the
//! handle a second owner, and the local is left alone: the direction that leaks,
//! never the one that cancels a task another owner awaits.
//!
//! Entry: one user function, read-only. Exit: the scalar `Future<T>` locals a
//! store may cancel first.

use std::collections::{HashMap, HashSet};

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
    /// How many copies of another local overwrite each local.
    copied_over: HashMap<LocalId, usize>,
    /// Locals read other than by an `await`, or written other than by a launch or a copy.
    named_elsewhere: HashSet<LocalId>,
    /// How many loops enclose the point being scanned.
    loop_depth: usize,
    /// The loop depth each launched handle was declared at.
    declared_at: HashMap<LocalId, usize>,
}

impl RelaunchScan {
    /// The handles of `f` a store may cancel before it overwrites them.
    pub(super) fn solely_owned_handles(f: &HirFunction) -> HashSet<LocalId> {
        let mut scan = Self::default();
        scan.visit_block(&f.body);
        let launched = scan.launched.iter().copied();
        launched
            .filter(|local| scan.each_overwrite_finds_its_own_task(*local))
            .filter(|local| !scan.named_elsewhere.contains(local))
            .collect()
    }

    /// Whether every store into `local` displaces a task no other name holds: they are all
    /// launches, or there is a single one.
    fn each_overwrite_finds_its_own_task(&self, local: LocalId) -> bool {
        let is_relaunched = self.relaunched.contains(&local);
        match self.copied_over.get(&local) {
            None => is_relaunched,
            Some(&copies) => copies == 1 && !is_relaunched,
        }
    }

    /// Note the copy that overwrites `local`. One a loop repeats would find, at its second
    /// turn, the handle the first turn copied.
    fn note_copy_over(&mut self, local: LocalId) {
        *self.copied_over.entry(local).or_default() += 1;
        let declared_at = self.declared_at.get(&local);
        if declared_at.is_some_and(|depth| self.loop_depth > *depth) {
            self.named_elsewhere.insert(local);
        }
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
            let handle = decl.launched_handle();
            self.launched.extend(handle);
            self.declared_at
                .extend(handle.map(|local| (local, self.loop_depth)));
        }
        let repeats = usize::from(stmt.kind.is_loop());
        self.loop_depth += repeats;
        walk_hir_stmt(self, stmt);
        self.loop_depth -= repeats;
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
                match (expr.local_overwritten_by_copy(), &assign.target) {
                    (Some(local), _) => self.note_copy_over(local),
                    (None, HirLValue::Local(local)) => {
                        self.named_elsewhere.insert(*local);
                    }
                    (None, _) => {}
                }
                walk_hir_expr(self, expr);
            }
            HirExprKind::Await(awaited) => self.visit_awaited(&awaited.future),
            HirExprKind::AwaitTimeout(bounded) => {
                self.visit_awaited(&bounded.future);
                self.visit_expr(&bounded.deadline);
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

    /// `g` holds a task of its own and `h` another: `body` stores one in the other.
    fn a_copy_cancels_the_displaced_handle(body: &str) -> bool {
        cancels_the_displaced_handle(&format!(
            "var g : Future<i32> = spawn work(); let h : Future<i32> = spawn work(); {body}"
        ))
    }

    #[test]
    fn test_copy_over_a_handle_never_read_or_only_awaited_cancels_the_old_one() {
        for body in [
            "g = h; return await g;",
            "g = h; return await h;",
            "g = h; return 0;",
            "if (1 < 2) { g = h; } return await g;",
            "let r : i32 = await g; g = h; return r + await g;",
            "for (i of 0..3) { var k : Future<i32> = spawn work(); k = h; } return 0;",
        ] {
            assert!(a_copy_cancels_the_displaced_handle(body), "{body}");
        }
    }

    /// After a copy, two names hold one task: a second store must not cancel it.
    #[test]
    fn test_copy_that_is_not_the_only_overwrite_cancels_nothing() {
        for body in [
            "g = h; g = spawn work(); return await h + await g;",
            "g = spawn work(); g = h; return await g;",
            "g = h; g = h; return await h;",
            "for (i of 0..3) { g = h; } return await h;",
            "while (1 < 2) { if (2 < 1) { g = h; } } return await h;",
        ] {
            assert!(!a_copy_cancels_the_displaced_handle(body), "{body}");
        }
    }

    #[test]
    fn test_copy_over_a_handle_with_a_second_name_cancels_nothing() {
        for body in [
            "let k : Future<i32> = g; g = h; return await k + await g;",
            "let r : i32 = keep(g); g = h; return r + await g;",
            "g = g; return await g + await h;",
        ] {
            assert!(!a_copy_cancels_the_displaced_handle(body), "{body}");
        }
    }

    #[test]
    fn test_copy_over_a_handle_that_was_not_launched_here_cancels_nothing() {
        assert!(!cancels_the_displaced_handle(
            "let h : Future<i32> = spawn work(); var g : Future<i32> = h; g = spawn work(); \
             return await h + await g;"
        ));
    }
}
