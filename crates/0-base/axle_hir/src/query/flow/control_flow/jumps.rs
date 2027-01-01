//! Jump-aware control-flow queries: which blocks leave their join point and
//! which loop bodies can `break` / `continue`. Companion of [`super`]'s
//! termination queries.

use super::TailExpression;
use crate::expr::{ControlFlowRef, HirExpr};
use crate::query::Probe;
use crate::stmt::{HirBlock, HirElseRef, HirLoop, HirStmt, HirStmtKind};
use crate::visitor::{walk_hir_stmt, HirVisit};

/// Which jumps out of a loop body a search counts.
#[derive(Clone, Copy, Debug)]
enum LoopJump {
    /// Only `break`.
    Break,
    /// Only `continue`.
    Continue,
    /// `break` and `continue`.
    BreakOrContinue,
}

impl LoopJump {
    fn counts_break(self) -> bool {
        match self {
            Self::Break | Self::BreakOrContinue => true,
            Self::Continue => false,
        }
    }

    fn counts_continue(self) -> bool {
        match self {
            Self::Continue | Self::BreakOrContinue => true,
            Self::Break => false,
        }
    }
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

    /// `true` when this block contains a `continue` that targets the enclosing
    /// loop, wherever a statement can sit: the arm of a `match`, the branch of
    /// a ternary and the tail of a block as well as a plain statement.
    pub fn can_continue(&self) -> bool {
        self.can_jump(LoopJump::Continue)
    }

    /// `true` when some path through this block, taken as the body of a loop, ends the
    /// loop before its header does or skips the rest of an iteration: a `return`, a
    /// `throw`, or a `break` / `continue` of that loop. Each counts wherever a statement
    /// can sit, the arm of a `match` some expression reads included.
    pub fn can_leave_early(&self) -> bool {
        self.can_break_or_continue() || self.any_stmt(HirStmt::leaves_the_function)
    }

    fn can_jump(&self, jumps: LoopJump) -> bool {
        let mut search = JumpSearch::of(jumps);
        search.visit_block(self);
        search.found
    }
}

impl HirStmt {
    /// `true` when some path through this statement leaves the function by a `return`
    /// or a `throw`, wherever a statement can sit.
    pub fn can_leave_the_function(&self) -> bool {
        self.any_stmt(HirStmt::leaves_the_function)
    }

    fn leaves_the_function(&self) -> Probe {
        Probe::found_when(matches!(
            self.kind,
            HirStmtKind::Return(_) | HirStmtKind::Throw(_)
        ))
    }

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
            HirStmtKind::Block(b) | HirStmtKind::LeaveTry(b) => b.leaves_join(),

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
    /// `true` when no path through this expression hands a value to what reads
    /// it: each one leaves the function ([`HirExpr::diverges`]) or jumps to the
    /// enclosing loop. An arm like that gives its `match` no value and no type.
    pub fn leaves_join(&self) -> bool {
        if self.diverges() {
            return true;
        }
        match self.as_control_flow() {
            Some(ControlFlowRef::Block(block)) => block.leaves_join(),
            Some(ControlFlowRef::Match(choice)) => {
                !choice.arms.is_empty() && choice.arms.iter().all(|arm| arm.body.leaves_join())
            }
            Some(ControlFlowRef::Ternary(choice)) => {
                choice.then_expr.leaves_join() && choice.else_expr.leaves_join()
            }
            Some(ControlFlowRef::NullCoalesce(_) | ControlFlowRef::MatchType(_)) | None => false,
        }
    }
}

/// The search for a jump that targets the loop around a body.
///
/// It rides the canonical walk, so a jump is found wherever a statement can
/// sit, an operand of a call included. A nested loop swallows the jumps of its
/// body and none of its header: a jump written in its test, update or init
/// leaves it toward the loop the search is about.
struct JumpSearch {
    jumps: LoopJump,
    found: bool,
}

impl JumpSearch {
    fn of(jumps: LoopJump) -> Self {
        Self {
            jumps,
            found: false,
        }
    }

    fn visit_header(&mut self, nested: HirLoop<'_>) {
        match nested {
            HirLoop::While(w) => self.visit_expr(&w.condition),
            HirLoop::DoWhile(dw) => self.visit_expr(&dw.condition),
            HirLoop::ForOf(fo) => self.visit_expr(&fo.iterable),
            HirLoop::For(fl) => {
                if let Some(init) = &fl.init {
                    self.visit_stmt(init);
                }
                if let Some(condition) = &fl.condition {
                    self.visit_expr(condition);
                }
                if let Some(update) = &fl.update {
                    self.visit_expr(update);
                }
            }
        }
    }
}

impl HirVisit for JumpSearch {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.found {
            return;
        }
        if matches!(stmt.kind, HirStmtKind::Break) {
            self.found = self.jumps.counts_break();
        }
        if matches!(stmt.kind, HirStmtKind::Continue) {
            self.found = self.jumps.counts_continue();
        }
        match stmt.kind.as_loop() {
            Some(nested) => self.visit_header(nested),
            None => walk_hir_stmt(self, stmt),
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

    /// A statement that evaluates a block, as an expression may hold one.
    fn evaluated_block(stmts: Vec<HirStmt>) -> HirStmt {
        let held = unit_expr(HirExprKind::Block(Box::new(block(stmts))));
        stmt(HirStmtKind::Expression(held))
    }

    #[test]
    fn test_can_leave_early_finds_an_exit_an_expression_holds() {
        for exit in [return_stmt(), break_stmt(), continue_stmt()] {
            assert!(block(vec![evaluated_block(vec![exit])]).can_leave_early());
        }
        assert!(!block(vec![evaluated_block(Vec::new())]).can_leave_early());
    }

    /// A nested loop keeps its `break` for itself, and no loop keeps a `return`.
    #[test]
    fn test_can_leave_early_asks_which_loop_an_exit_leaves() {
        let own_break = while_stmt(block(vec![break_stmt()]));
        let own_continue = while_stmt(block(vec![continue_stmt()]));
        assert!(!block(vec![own_break, own_continue]).can_leave_early());

        let returning = while_stmt(block(vec![return_stmt()]));
        assert!(block(vec![returning]).can_leave_early());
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
    fn test_block_can_continue_sees_a_continue_and_no_break() {
        assert!(block(vec![stmt(HirStmtKind::Continue)]).can_continue());
        assert!(!block(vec![break_stmt()]).can_continue());
    }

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

#[cfg(test)]
#[path = "jumps_tests.rs"]
mod jumps_tests;
