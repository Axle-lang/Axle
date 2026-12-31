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
//! The task `other` holds then has two names. The frame gives it up through `other`
//! at every exit when both end there: they are declared in one block, neither is read
//! but by an `await`, and no `defer` reads one, which would run after the handle of a
//! later declaration is given up.
//!
//! Any other read (a copy, a store, an argument, a capture) may have given the
//! handle a second owner, and the local is left alone: the direction that leaks,
//! never the one that cancels a task another owner awaits.
//!
//! Entry: one user function, read-only. Exit: the scalar `Future<T>` locals a
//! store may cancel first, and those an exit may.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::mem;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use super::abandoned::{HandleCopy, HandleMove};

/// A block of the body, numbered in the order the scan enters them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct BlockNumber {
    number: usize,
}

/// Where a launched handle is declared.
#[derive(Debug, Clone, Copy)]
struct Declaration {
    block: BlockNumber,
    loop_depth: usize,
}

/// What a scan of one body found about the locals it launches into.
#[derive(Default)]
pub(super) struct RelaunchScan {
    /// The future locals declared from a launch.
    launched: HashMap<LocalId, Declaration>,
    /// Locals a later launch overwrites.
    relaunched: HashSet<LocalId>,
    /// Every copy of one local over another.
    copies: Vec<HandleCopy>,
    /// Locals a `defer` awaits.
    awaited_by_a_defer: HashSet<LocalId>,
    /// Locals read other than by an `await` or a copy, or written other than by a launch or a copy.
    named_elsewhere: HashSet<LocalId>,
    /// How many loops enclose the point being scanned.
    loop_depth: usize,
    /// How many `defer` bodies enclose the point being scanned.
    defer_depth: usize,
    /// The block being scanned.
    block: BlockNumber,
    /// How many blocks the scan has entered.
    blocks_entered: usize,
}

impl RelaunchScan {
    /// The scan of the body of `f`.
    pub(super) fn of(f: &HirFunction) -> Self {
        let mut scan = Self::default();
        scan.visit_block(&f.body);
        scan
    }

    /// The handles a store may cancel before it overwrites them.
    pub(super) fn solely_owned_handles(&self) -> HashSet<LocalId> {
        let launched = self.launched.keys().copied();
        launched
            .filter(|local| self.each_overwrite_finds_its_own_task(*local))
            .filter(|local| !self.has_another_name(*local))
            .collect()
    }

    /// The handles copied over another one that every exit may give up: the copy is the
    /// only other name, and it ends where they do.
    pub(super) fn copied_handles(&self) -> BTreeSet<LocalId> {
        let copies = self.copies.iter().copied();
        copies
            .filter(|copy| self.ends_with_its_source(*copy))
            .map(|copy| copy.source)
            .collect()
    }

    /// Whether the two names of `copy` are the only ones of the task from the copy on,
    /// and end at the same exits.
    fn ends_with_its_source(&self, copy: HandleCopy) -> bool {
        let HandleCopy { target, source } = copy;
        let only_awaited = |local: LocalId| {
            !self.named_elsewhere.contains(&local) && !self.awaited_by_a_defer.contains(&local)
        };
        self.share_a_block(target, source)
            && only_awaited(target)
            && only_awaited(source)
            && self.each_overwrite_finds_its_own_task(target)
            && !self.is_copied(target)
            && !self.is_overwritten(source)
            && self.copies_of(source) == 1
    }

    /// Whether a launch of the same block declares both locals.
    fn share_a_block(&self, one: LocalId, other: LocalId) -> bool {
        match (self.launched.get(&one), self.launched.get(&other)) {
            (Some(one), Some(other)) => one.block == other.block,
            (None, _) | (_, None) => false,
        }
    }

    /// Whether a name other than `local` may hold the task it launched.
    fn has_another_name(&self, local: LocalId) -> bool {
        self.named_elsewhere.contains(&local) || self.is_copied(local)
    }

    fn is_copied(&self, local: LocalId) -> bool {
        self.copies_of(local) > 0
    }

    fn is_overwritten(&self, local: LocalId) -> bool {
        self.relaunched.contains(&local) || self.copies_over(local) > 0
    }

    /// How many copies read the handle of `source`.
    fn copies_of(&self, source: LocalId) -> usize {
        let copies = self.copies.iter();
        copies.filter(|copy| copy.source == source).count()
    }

    /// How many copies overwrite `target`.
    fn copies_over(&self, target: LocalId) -> usize {
        let copies = self.copies.iter();
        copies.filter(|copy| copy.target == target).count()
    }

    /// Whether every store into `local` displaces a task no other name holds: they are all
    /// launches, or there is a single one.
    fn each_overwrite_finds_its_own_task(&self, local: LocalId) -> bool {
        let is_relaunched = self.relaunched.contains(&local);
        match self.copies_over(local) {
            0 => is_relaunched,
            copies => copies == 1 && !is_relaunched,
        }
    }

    /// Note a copy. One a loop repeats would find in its target, at its second turn, the
    /// handle the first turn copied.
    fn note_copy(&mut self, copy: HandleCopy) {
        self.copies.push(copy);
        let declared = self.launched.get(&copy.target);
        if declared.is_some_and(|target| self.loop_depth > target.loop_depth) {
            self.named_elsewhere.insert(copy.target);
        }
    }

    /// Visit the operand of an `await`: a bare local there is consumed, so it is
    /// no second name of the handle.
    fn visit_awaited(&mut self, future: &HirExpr) {
        match future.kind {
            HirExprKind::Local(local) if self.defer_depth > 0 => {
                self.awaited_by_a_defer.insert(local);
            }
            HirExprKind::Local(_) => {}
            _ => self.visit_expr(future),
        }
    }
}

impl HirVisit for RelaunchScan {
    fn visit_block(&mut self, block: &HirBlock) {
        self.blocks_entered += 1;
        let entered = BlockNumber {
            number: self.blocks_entered,
        };
        let enclosing = mem::replace(&mut self.block, entered);
        walk_hir_block(self, block);
        self.block = enclosing;
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let declaration = Declaration {
                block: self.block,
                loop_depth: self.loop_depth,
            };
            let handle = decl.launched_handle();
            self.launched
                .extend(handle.map(|local| (local, declaration)));
        }
        let repeats = usize::from(stmt.kind.is_loop());
        let defers = usize::from(matches!(stmt.kind, HirStmtKind::Defer(_)));
        self.loop_depth += repeats;
        self.defer_depth += defers;
        walk_hir_stmt(self, stmt);
        self.defer_depth -= defers;
        self.loop_depth -= repeats;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(local) = expr.local_overwritten_by_launch() {
            self.relaunched.insert(local);
            walk_hir_expr(self, expr);
            return;
        }
        if let Some(copy) = expr.handle_copy() {
            self.note_copy(copy);
            return;
        }
        match &expr.kind {
            HirExprKind::Local(local) => {
                self.named_elsewhere.insert(*local);
            }
            HirExprKind::Assign(assign) => {
                if let HirLValue::Local(local) = assign.target {
                    self.named_elsewhere.insert(local);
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

    /// The names of the locals of `body` whose handle it cancels.
    fn cancelled_names(body: &str) -> Vec<String> {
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
            .map(|local| local.name.clone())
            .collect()
    }

    /// Whether a relaunch in `body` cancels the handle it displaces: the pass
    /// saves that handle in a local of its own, which the source never names.
    fn cancels_the_displaced_handle(body: &str) -> bool {
        cancelled_names(body)
            .iter()
            .any(|name| !["g", "h"].contains(&name.as_str()))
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

    /// `g` and `h` each launch a task: whether `body` gives up, at its exits, the one
    /// `h` holds.
    fn gives_up_the_copied_handle(body: &str) -> bool {
        cancelled_names(&format!(
            "var g : Future<i32> = spawn work(); let h : Future<i32> = spawn work(); {body}"
        ))
        .contains(&"h".to_owned())
    }

    #[test]
    fn test_copied_handle_only_awaited_is_given_up_at_the_exits() {
        for body in [
            "g = h; return 0;",
            "g = h; return await g;",
            "g = h; return await h;",
            "g = h; if (1 < 2) { return await g; } return 0;",
            "if (1 < 2) { g = h; } return await g;",
            "if (1 < 2) { g = h; } return await h;",
        ] {
            assert!(gives_up_the_copied_handle(body), "{body}");
        }
    }

    /// A third name, or one read by something else than an `await`, may still hold the
    /// task when the exit runs.
    #[test]
    fn test_copied_handle_another_owner_may_hold_is_left_alone() {
        for body in [
            "g = h; return keep(g);",
            "g = h; return keep(h);",
            "g = h; let k : Future<i32> = g; return await k;",
            "g = h; let k : Future<i32> = h; return await k;",
            "var k : Future<i32> = spawn work(); g = h; k = g; return await k;",
            "var k : Future<i32> = spawn work(); g = h; k = h; return await k;",
            "g = h; g = spawn work(); return await g;",
            "g = h; g = h; return await g;",
            "for (i of 0..3) { g = h; } return await g;",
        ] {
            assert!(!gives_up_the_copied_handle(body), "{body}");
        }
    }

    /// The target outlives the source: an exit of the inner block would give up a task
    /// the outer one still awaits.
    #[test]
    fn test_copied_handle_of_an_inner_block_is_left_alone() {
        for body in [
            "if (1 < 2) { let h : Future<i32> = spawn work(); g = h; } return await g;",
            "{ let h : Future<i32> = spawn work(); g = h; } return await g;",
        ] {
            let names = cancelled_names(&format!("var g : Future<i32> = spawn work(); {body}"));
            assert!(!names.contains(&"h".to_owned()), "{body}: {names:?}");
        }
    }

    /// The exit gives `h` up before it runs a `defer` written ahead of its declaration.
    #[test]
    fn test_copied_handle_a_defer_awaits_is_left_alone() {
        let names = cancelled_names(
            "var g : Future<i32> = spawn work(); defer { let r : i32 = await g; } \
             let h : Future<i32> = spawn work(); g = h; return 0;",
        );
        assert!(!names.contains(&"h".to_owned()), "{names:?}");
    }

    #[test]
    fn test_copy_over_a_handle_that_was_not_launched_here_cancels_nothing() {
        assert!(!cancels_the_displaced_handle(
            "let h : Future<i32> = spawn work(); var g : Future<i32> = h; g = spawn work(); \
             return await h + await g;"
        ));
    }
}
