//! The loop statements, classified once — a view of `HirStmtKind` for the
//! passes that act on loops and nothing else.
//!
//! The match that decides "is this a loop" lives here, beside the enum, and
//! names every statement kind: a kind added later breaks this file and nowhere
//! else, and every reader of [`HirStmtKind::as_loop`] inherits the answer
//! instead of carrying its own list with a `_` in it.

use axle_hir_core::ids::HirNodeId;

use crate::stmt::{
    HirBlock, HirBoundsPrecheck, HirDoWhileStmt, HirForLoopStmt, HirForOfStmt, HirStmtKind,
    HirWhileStmt,
};

/// A loop statement, read-only.
#[derive(Clone, Copy, Debug)]
pub enum HirLoop<'a> {
    /// `for x of range_or_array { … }`.
    ForOf(&'a HirForOfStmt),
    /// `while cond { … }`.
    While(&'a HirWhileStmt),
    /// `do { … } while cond`.
    DoWhile(&'a HirDoWhileStmt),
    /// `for (init; cond; update) { … }`.
    For(&'a HirForLoopStmt),
}

/// A loop statement, for writing — the variants of [`HirLoop`].
#[derive(Debug)]
pub enum HirLoopMut<'a> {
    /// `for x of range_or_array { … }`.
    ForOf(&'a mut HirForOfStmt),
    /// `while cond { … }`.
    While(&'a mut HirWhileStmt),
    /// `do { … } while cond`.
    DoWhile(&'a mut HirDoWhileStmt),
    /// `for (init; cond; update) { … }`.
    For(&'a mut HirForLoopStmt),
}

/// Every statement kind that is not a loop, as one pattern the two
/// classifiers below share — so they stay exhaustive and cannot disagree.
macro_rules! not_a_loop {
    () => {
        HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Throw(_)
            | HirStmtKind::If(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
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
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::Error
    };
}

impl HirStmtKind {
    /// The loop this statement is, or `None`.
    pub fn as_loop(&self) -> Option<HirLoop<'_>> {
        match self {
            HirStmtKind::ForOf(fo) => Some(HirLoop::ForOf(fo)),
            HirStmtKind::While(w) => Some(HirLoop::While(w)),
            HirStmtKind::DoWhile(dw) => Some(HirLoop::DoWhile(dw)),
            HirStmtKind::ForLoop(fl) => Some(HirLoop::For(fl)),
            not_a_loop!() => None,
        }
    }

    /// Whether this statement runs its body once per turn.
    pub fn is_loop(&self) -> bool {
        self.as_loop().is_some()
    }

    /// [`Self::as_loop`], for writing.
    pub fn as_loop_mut(&mut self) -> Option<HirLoopMut<'_>> {
        match self {
            HirStmtKind::ForOf(fo) => Some(HirLoopMut::ForOf(fo)),
            HirStmtKind::While(w) => Some(HirLoopMut::While(w)),
            HirStmtKind::DoWhile(dw) => Some(HirLoopMut::DoWhile(dw)),
            HirStmtKind::ForLoop(fl) => Some(HirLoopMut::For(fl)),
            not_a_loop!() => None,
        }
    }
}

impl<'a> HirLoop<'a> {
    /// The loop's hoisted bounds prechecks; a `do-while` runs its body before
    /// any test and has none.
    pub fn bounds_prechecks(&self) -> &'a [HirBoundsPrecheck] {
        match self {
            HirLoop::ForOf(fo) => &fo.bounds_prechecks,
            HirLoop::While(w) => &w.bounds_prechecks,
            HirLoop::For(fl) => &fl.bounds_prechecks,
            HirLoop::DoWhile(_) => &[],
        }
    }

    /// The node the loop is named by within its function: the iterable of a
    /// `for … of`, the test of every other form. A statement carries no id of
    /// its own, so a decision filed against a loop, or a pass looking one up
    /// again, keys it by this node. `None` for a C-style `for` with no test.
    pub fn anchor(&self) -> Option<HirNodeId> {
        match self {
            HirLoop::ForOf(fo) => Some(fo.iterable.id),
            HirLoop::While(w) => Some(w.condition.id),
            HirLoop::DoWhile(dw) => Some(dw.condition.id),
            HirLoop::For(fl) => fl.condition.as_ref().map(|c| c.id),
        }
    }
}

impl<'a> HirLoopMut<'a> {
    /// The loop read-only, for a question asked before writing.
    pub fn as_loop(&self) -> HirLoop<'_> {
        match self {
            HirLoopMut::ForOf(fo) => HirLoop::ForOf(fo),
            HirLoopMut::While(w) => HirLoop::While(w),
            HirLoopMut::DoWhile(dw) => HirLoop::DoWhile(dw),
            HirLoopMut::For(fl) => HirLoop::For(fl),
        }
    }

    /// The loop's body and, for a loop that carries them, its hoisted bounds
    /// prechecks — a `do-while` runs its body before any test and has none.
    pub fn body_and_prechecks(&mut self) -> (&mut HirBlock, Option<&mut Vec<HirBoundsPrecheck>>) {
        match self {
            HirLoopMut::ForOf(fo) => (&mut fo.body, Some(&mut fo.bounds_prechecks)),
            HirLoopMut::While(w) => (&mut w.body, Some(&mut w.bounds_prechecks)),
            HirLoopMut::For(fl) => (&mut fl.body, Some(&mut fl.bounds_prechecks)),
            HirLoopMut::DoWhile(dw) => (&mut dw.body, None),
        }
    }
}
