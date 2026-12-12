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
    /// constrain the merged assigned-set. Unlike `HirBlock::can_break` (which
    /// finds a `break` *anywhere* in the block), this only fires when the
    /// jump is in **terminal** position — code after a mid-block `break` still
    /// reaches the join.
    ///
    /// The predicate is conservative: it claims "leaves" only when it can prove
    /// control never falls through, so a dropped arm is always genuinely
    /// divergent (never masking a real read-of-uninitialised).
    pub fn leaves_join(&self) -> bool {
        self.terminates(TailExpression::FallsThrough)
            || self.stmts.last().is_some_and(HirStmt::leaves_via_jump)
    }

    /// `true` when this block contains a `break` that targets the enclosing loop
    /// (a nested loop swallows the `break` of its body, not one in its update).
    /// Drives the infinite-loop divergence arms of [`HirStmt::terminates`].
    pub(super) fn can_break(&self) -> bool {
        self.can_jump(LoopJump::Break)
    }

    /// `true` when this block contains a `break` **or** `continue` that targets the
    /// enclosing loop (a nested loop swallows the jumps of its body). When this
    /// holds, an iteration can end before the body's last statement, so what
    /// that statement establishes is not established on every iteration.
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

            // A nested loop's jump targets enclose its body alone: a jump in its
            // body is its own, one written in its test, update or init leaves it
            // toward the loop this search is about.
            HirStmtKind::While(w) => w.condition.can_jump(jumps),
            HirStmtKind::DoWhile(dw) => dw.condition.can_jump(jumps),
            HirStmtKind::ForLoop(fl) => {
                fl.init.as_deref().is_some_and(|s| s.can_jump(jumps))
                    || fl.condition.as_ref().is_some_and(|c| c.can_jump(jumps))
                    || fl.update.as_ref().is_some_and(|u| u.can_jump(jumps))
            }
            HirStmtKind::ForOf(fo) => fo.iterable.can_jump(jumps),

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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::{HirExprKind, HirMatchType, HirMatchTypeArm, HirMatchTypePattern};
    use crate::stmt::{
        HirCatchClause, HirElse, HirForLoopStmt, HirIfStmt, HirSynchronizedStmt, HirTryCatchStmt,
        HirWhileStmt,
    };

    fn int_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        )
    }

    fn unit_expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::Unit, kind)
    }

    fn stmt(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, Span::dummy())
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn break_stmt() -> HirStmt {
        stmt(HirStmtKind::Break)
    }

    fn continue_stmt() -> HirStmt {
        stmt(HirStmtKind::Continue)
    }

    fn return_stmt() -> HirStmt {
        stmt(HirStmtKind::Return(Some(int_expr())))
    }

    fn if_stmt(then_block: HirBlock, else_arm: Option<HirElse>) -> HirStmt {
        stmt(HirStmtKind::If(HirIfStmt {
            condition: int_expr(),
            then_block,
            else_arm,
        }))
    }

    fn while_stmt(body: HirBlock) -> HirStmt {
        stmt(HirStmtKind::While(HirWhileStmt {
            condition: int_expr(),
            body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }))
    }

    fn catch_clause(body: HirBlock) -> HirCatchClause {
        HirCatchClause {
            exception_types: vec![HirType::User(TypeId::new(1))],
            variable: LocalId::new(0),
            variable_name: "e".into(),
            body,
            span: Span::dummy(),
            frame_field: None,
            binding_owned: false,
        }
    }

    /// A branch whose arms both leave the join is itself a jump out of the block.
    #[test]
    fn test_block_leaves_join_if_with_both_arms_jumping_is_true() {
        let branch = if_stmt(
            block(vec![break_stmt()]),
            Some(HirElse::Block(block(vec![continue_stmt()]))),
        );
        assert!(block(vec![branch]).leaves_join());
    }

    /// Without an `else` the false edge falls through to the join.
    #[test]
    fn test_block_leaves_join_if_without_else_is_false() {
        let branch = if_stmt(block(vec![break_stmt()]), None);
        assert!(!block(vec![branch]).leaves_join());
    }

    #[test]
    fn test_block_leaves_join_if_with_a_falling_else_arm_is_false() {
        let branch = if_stmt(
            block(vec![break_stmt()]),
            Some(HirElse::Block(block(vec![]))),
        );
        assert!(!block(vec![branch]).leaves_join());
    }

    #[test]
    fn test_block_leaves_join_else_if_chain_with_every_arm_jumping_is_true() {
        let inner = if_stmt(
            block(vec![continue_stmt()]),
            Some(HirElse::Block(block(vec![break_stmt()]))),
        );
        let chain = if_stmt(
            block(vec![break_stmt()]),
            Some(HirElse::ElseIf(Box::new(inner))),
        );
        assert!(block(vec![chain]).leaves_join());
    }

    #[test]
    fn test_block_leaves_join_else_if_chain_missing_final_else_is_false() {
        let inner = if_stmt(block(vec![continue_stmt()]), None);
        let chain = if_stmt(
            block(vec![break_stmt()]),
            Some(HirElse::ElseIf(Box::new(inner))),
        );
        assert!(!block(vec![chain]).leaves_join());
    }

    #[test]
    fn test_block_leaves_join_nested_block_ending_in_break_is_true() {
        let nested = stmt(HirStmtKind::Block(block(vec![break_stmt()])));
        assert!(block(vec![nested]).leaves_join());
    }

    /// A loop's own `break` leaves that loop, not the block around it, so a loop
    /// statement never makes its enclosing block leave the join.
    #[test]
    fn test_block_leaves_join_while_loop_is_false() {
        let looping = while_stmt(block(vec![break_stmt()]));
        assert!(!block(vec![looping]).leaves_join());
    }

    /// A `continue` is a jump for the do-while question and not for the
    /// `break`-only one, because it returns to the loop head rather than leaving.
    #[test]
    fn test_block_can_break_or_continue_sees_continue_where_break_does_not() {
        let body = block(vec![continue_stmt()]);
        assert!(!body.can_break());
        assert!(body.can_break_or_continue());
    }

    /// A nested loop swallows its own `break`, so it never reaches the enclosing body.
    #[test]
    fn test_block_can_break_nested_loop_swallows_its_break_is_false() {
        let body = block(vec![while_stmt(block(vec![break_stmt()]))]);
        assert!(!body.can_break());
    }

    /// A `break` in a nested `for`'s update is written outside that loop's
    /// body, so it leaves the loop around the `for`: this body can break.
    #[test]
    fn test_block_can_break_through_a_nested_for_update_is_true() {
        let breaking_update = unit_expr(HirExprKind::Block(Box::new(block(vec![break_stmt()]))));
        let nested = stmt(HirStmtKind::ForLoop(HirForLoopStmt {
            init: None,
            condition: None,
            update: Some(breaking_update),
            body: block(vec![]),
            meta: Default::default(),
            bounds_prechecks: Vec::new(),
        }));
        assert!(block(vec![nested]).can_break());
    }

    #[test]
    fn test_block_can_break_inside_try_catch_handler_is_true() {
        let guarded = HirTryCatchStmt {
            try_block: block(vec![]),
            catches: vec![catch_clause(block(vec![break_stmt()]))],
            finally_block: None,
            rethrow: Default::default(),
        };
        assert!(block(vec![stmt(HirStmtKind::TryCatch(guarded))]).can_break());
    }

    #[test]
    fn test_block_can_break_inside_finally_is_true() {
        let guarded = HirTryCatchStmt {
            try_block: block(vec![]),
            catches: vec![],
            finally_block: Some(block(vec![break_stmt()])),
            rethrow: Default::default(),
        };
        assert!(block(vec![stmt(HirStmtKind::TryCatch(guarded))]).can_break());
    }

    #[test]
    fn test_block_can_break_inside_defer_is_true() {
        let deferred = stmt(HirStmtKind::Defer(Box::new(break_stmt())));
        assert!(block(vec![deferred]).can_break());
    }

    #[test]
    fn test_block_can_break_inside_synchronized_is_true() {
        let locked = HirSynchronizedStmt {
            lock: int_expr(),
            body: block(vec![break_stmt()]),
            exclusion: Default::default(),
        };
        assert!(block(vec![stmt(HirStmtKind::Synchronized(locked))]).can_break());
    }

    #[test]
    fn test_block_can_break_inside_else_if_arm_is_true() {
        let nested = if_stmt(
            block(vec![]),
            Some(HirElse::Block(block(vec![break_stmt()]))),
        );
        let chain = if_stmt(block(vec![]), Some(HirElse::ElseIf(Box::new(nested))));
        assert!(block(vec![chain]).can_break());
    }

    #[test]
    fn test_block_can_break_inside_match_type_arm_is_true() {
        let dispatch = unit_expr(HirExprKind::MatchType(HirMatchType {
            scrutinee_ty: HirType::I32,
            arms: vec![HirMatchTypeArm {
                pattern: HirMatchTypePattern::Wildcard,
                body: unit_expr(HirExprKind::Block(Box::new(block(vec![break_stmt()])))),
                unsupported: None,
            }],
        }));
        assert!(block(vec![stmt(HirStmtKind::Expression(dispatch))]).can_break());
    }

    #[test]
    fn test_block_can_break_empty_block_is_false() {
        assert!(!block(vec![]).can_break());
    }

    /// One arm returns and the other breaks: each leaves the join by a different
    /// route, and the branch as a whole leaves it.
    #[test]
    fn test_stmt_leaves_join_if_arms_mixing_return_and_break_is_true() {
        let branch = if_stmt(
            block(vec![return_stmt()]),
            Some(HirElse::Block(block(vec![break_stmt()]))),
        );
        assert!(branch.leaves_join());
    }
}
