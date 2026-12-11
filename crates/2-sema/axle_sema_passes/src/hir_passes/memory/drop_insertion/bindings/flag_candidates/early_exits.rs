//! The moves a path out of the body can skip, read off the walk order.
//!
//! A move on a statement's spine of the declaring block runs whenever that
//! block's statements run, so block depth alone calls it unconditional. A
//! `return`, `throw`, `break` or `continue` written **earlier** in the body
//! leaves on paths that never reach it:
//!
//! ```text
//! fn f(own a : Node, n : i32) : void {
//!     if (n == 0) { return; }     // leaves with `a` still owed
//!     eat(own a);
//! }
//! ```
//!
//! Only a flag says which path ran, so such a move is conditional too.
//!
//! "Earlier" is walk order, so an exit in one branch also counts against a move
//! in a sibling branch: conservative, since a spurious flag costs a test and a
//! missed one is a double release.
//!
//! Entry: the scan's statements, in visit order. Exit: the locals a spine move
//! reaches after some earlier exit.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::HirExpr;
use axle_hir::stmt::HirStmtKind;

use crate::hir_passes::memory::drop_insertion::bindings::departure_doors::DepartureDoors;

/// Whether a statement that leaves the enclosing path was walked already.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum ExitBefore {
    /// No `return`, `throw`, `break` or `continue` walked yet.
    #[default]
    NotYet,
    /// One was walked: later code is reached on some paths only.
    Walked,
}

/// The spine moves that follow an exit, collected during the scan.
#[derive(Default)]
pub(super) struct EarlyExits {
    seen: ExitBefore,
    moved_after: HashSet<LocalId>,
}

impl EarlyExits {
    /// Record the locals the spine of `expr` moves when an exit was walked
    /// before it. A block's tail is asked after its statements, since it runs
    /// after them.
    pub(super) fn note_spine_moves(&mut self, doors: DepartureDoors<'_>, expr: &HirExpr) {
        if self.seen == ExitBefore::Walked {
            self.moved_after
                .extend(doors.on_spine(expr).into_iter().map(|door| door.local));
        }
    }

    /// Record `stmt`, once the moves on its own spine are noted: a statement
    /// that leaves skips everything written after it.
    pub(super) fn note_statement(&mut self, stmt: &HirStmtKind) {
        let leaves = matches!(
            stmt,
            HirStmtKind::Return(_)
                | HirStmtKind::Throw(_)
                | HirStmtKind::Break
                | HirStmtKind::Continue
        );
        if leaves {
            self.seen = ExitBefore::Walked;
        }
    }

    /// `true` when a spine move of `local` was reached after an earlier exit.
    pub(super) fn moved_after_an_exit(&self, local: LocalId) -> bool {
        self.moved_after.contains(&local)
    }
}
