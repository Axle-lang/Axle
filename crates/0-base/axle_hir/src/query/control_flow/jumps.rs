//! Jump-aware control-flow queries: which blocks leave their join point and
//! which loop bodies can `break` / `continue`. Companion of [`super`]'s
//! termination queries.

use super::TailExpression;
use crate::expr::{ControlFlowRef, HirExpr};
use crate::stmt::{HirBlock, HirElseRef, HirStmt, HirStmtKind};

/// Which jumps out of a loop body a search counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopJump {
    /// Only `break`.
    Break,
    /// `break` and `continue`.
    BreakOrContinue,
}

impl HirBlock {
    /// `true` when every path through this block leaves the point that would
    /// follow it — either by leaving the function (`return` / `throw` /
    /// divergent loop, i.e. [`HirBlock::terminates`]) or by branching out of the
    /// enclosing block via a terminal `break` / `continue`.
    ///
    /// Definite-assignment uses this to decide which arms of a branch join
    /// still reach the merge point: an arm that leaves the join cannot
    /// constrain the merged assigned-set. Unlike [`HirBlock::can_break`] (which
    /// finds a `break` *anywhere* in the block), this only fires when the
    /// jump is in **terminal** position — code after a mid-block `break` still
    /// reaches the join. The predicate is conservative: it claims "leaves"
    /// only when it can prove control never falls through, so a dropped arm is
    /// always genuinely divergent (never masking a real read-of-uninitialised).
    pub fn leaves_join(&self) -> bool {
        self.terminates(TailExpression::FallsThrough)
            || self.stmts.last().is_some_and(HirStmt::leaves_via_jump)
    }

    /// `true` when this block contains a `break` that targets the enclosing loop
    /// (a nested loop swallows its own `break`). Drives the infinite-loop
    /// divergence arms of [`HirStmt::terminates`].
    pub(super) fn can_break(&self) -> bool {
        self.can_jump(LoopJump::Break)
    }

    /// `true` when this block contains a `break` **or** `continue` that targets the
    /// enclosing loop (a nested loop swallows its own). A do-while's first
    /// iteration is guaranteed to run its body to the end **only** when neither can
    /// fire — either jump can skip a tail statement (a `continue` jumps to the
    /// condition test, a `break` out of the loop), so a definite-assignment pass
    /// must not thread a do-while body's assignments straight through when this
    /// holds.
    pub fn can_break_or_continue(&self) -> bool {
        self.can_jump(LoopJump::BreakOrContinue)
    }

    pub(super) fn can_jump(&self, jumps: LoopJump) -> bool {
        // Descend the tail `result` expression too, not only the statements: a `break`
        // can sit in the block's trailing value position (`{ …; { break } }`). Its
        // sibling `HirBlock::terminates` already threads `self.result`; dropping it here
        // mis-classifies a loop whose only `break` is in tail position as divergent.
        self.stmts.iter().any(|s| s.can_jump(jumps))
            || self.result.as_deref().is_some_and(|e| e.can_jump(jumps))
    }
}

impl HirStmt {
    /// `true` when this statement's every path leaves the enclosing block before its
    /// fall-through exit: it terminates the function ([`HirStmt::terminates`]) or
    /// branches out via a terminal `break` / `continue`. The statement-level
    /// counterpart of [`HirBlock::leaves_join`], used for an `else if` arm.
    pub fn leaves_join(&self) -> bool {
        self.terminates(TailExpression::FallsThrough) || self.leaves_via_jump()
    }

    /// `true` when this statement unconditionally transfers control out of the
    /// enclosing block via `break` / `continue` (to an enclosing loop) on
    /// every path — the terminal-jump half of [`HirBlock::leaves_join`].
    /// (`return` / `throw` are the [`HirBlock::terminates`] half, handled by
    /// [`HirBlock::leaves_join`] directly, so they are `false` here.)
    fn leaves_via_jump(&self) -> bool {
        match &self.kind {
            HirStmtKind::Break | HirStmtKind::Continue => true,
            // A nested block leaves iff its own tail leaves.
            HirStmtKind::Block(b) => b.leaves_join(),
            // An `if` leaves only when *every* arm leaves (then + else / else-if).
            HirStmtKind::If(i) => {
                i.then_block.leaves_join()
                    && match i.else_branch() {
                        Some(HirElseRef::Block(b)) => b.leaves_join(),
                        Some(HirElseRef::ElseIf(ei)) => ei.leaves_join(),
                        None => false,
                    }
            }
            // Everything else does not unconditionally break/continue out of the
            // enclosing block. Enumerated explicitly (no wildcard) so a new
            // `HirStmtKind` forces a decision here, matching the sibling walks.
            HirStmtKind::Return(_)
            | HirStmtKind::Throw(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::VariableDecl(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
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
            | HirStmtKind::Error => false,
        }
    }

    pub(super) fn can_jump(&self, jumps: LoopJump) -> bool {
        match &self.kind {
            HirStmtKind::Break => true,
            HirStmtKind::Continue => jumps == LoopJump::BreakOrContinue,
            HirStmtKind::Block(b) => b.can_jump(jumps),
            HirStmtKind::If(i) => {
                i.then_block.can_jump(jumps)
                    || i.else_block().is_some_and(|b| b.can_jump(jumps))
                    || i.else_if().is_some_and(|s| s.can_jump(jumps))
            }
            HirStmtKind::TryCatch(tc) => {
                tc.try_block.can_jump(jumps)
                    || tc.catches.iter().any(|c| c.body.can_jump(jumps))
                    || tc.finally_block.as_ref().is_some_and(|b| b.can_jump(jumps))
            }
            HirStmtKind::Synchronized(s) => s.body.can_jump(jumps),
            HirStmtKind::Defer(inner) => inner.can_jump(jumps),
            // Statement-position expressions can carry a control-flow shape
            // whose own statements include a `Break` (`let _ = { break; 0 };`).
            HirStmtKind::Expression(e) => e.can_jump(jumps),
            HirStmtKind::Return(Some(e)) => e.can_jump(jumps),
            HirStmtKind::VariableDecl(v) => v.init.as_ref().is_some_and(|e| e.can_jump(jumps)),
            // Nested loops swallow their own `break` / `continue`.
            HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_) => false,
            // Cannot reach a `break` / `continue` that targets this loop.
            // Enumerated explicitly (no wildcard) so a new `HirStmtKind` forces a
            // decision here.
            HirStmtKind::Return(None)
            | HirStmtKind::Throw(_)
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
            | HirStmtKind::Error => false,
        }
    }
}

impl HirExpr {
    /// `true` when `expr` carries a control-flow shape whose nested
    /// statements contain a `break` reachable at the enclosing loop's nesting
    /// level.
    ///
    /// Variant selection is routed through [`HirExpr::as_control_flow`] — the
    /// single closed classifier of "control flow in value position" — and the
    /// resulting [`ControlFlowRef`] is matched exhaustively (no wildcard). A
    /// non-control-flow expression yields `None` and categorically cannot hold
    /// a statement-level `break`, so it is `false`. This shares the classifier
    /// with [`ControlFlowRef::for_each_branch`] (the escape/arena value-out
    /// walk): adding a new control-flow variant breaks *both* matches at
    /// compile time, so neither can silently regrow a blind spot (e.g. a
    /// walk that skips `NullCoalesce`).
    ///
    /// The break-reachable positions are wider than the escape value-out set:
    /// a `Block` descends into its statements (its tail is *not* a value-out
    /// branch for escape, but a `break` can sit anywhere in its body), and a
    /// `Match` arm's `guard` is searched as well as its `body`. These extra
    /// positions are why this walk matches `ControlFlowRef` directly rather
    /// than reusing `for_each_branch`.
    pub(super) fn can_jump(&self, jumps: LoopJump) -> bool {
        let Some(cf) = self.as_control_flow() else {
            return false;
        };
        let go = |e: &HirExpr| e.can_jump(jumps);
        match cf {
            ControlFlowRef::Block(b) => b.can_jump(jumps),
            ControlFlowRef::Ternary(c) => go(&c.then_expr) || go(&c.else_expr),
            ControlFlowRef::Match(m) => m
                .arms
                .iter()
                .any(|a| go(&a.body) || a.guard.as_ref().is_some_and(|g| g.can_jump(jumps))),
            ControlFlowRef::NullCoalesce(nc) => go(&nc.lhs) || go(&nc.rhs),
            ControlFlowRef::MatchType(m) => m.arms.iter().any(|a| go(&a.body)),
        }
    }
}
