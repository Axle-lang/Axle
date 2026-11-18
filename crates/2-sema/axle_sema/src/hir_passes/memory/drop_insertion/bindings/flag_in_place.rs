//! A flagged name handed on off a statement's spine is marked at the argument.
//!
//! `flag_moves_before` marks a move that sits on the spine of a statement (the
//! statement's own call, a call nested in its arguments, the call a store
//! keeps) with `flag = true;` written ahead of the statement: the statement
//! evaluates that call whenever it runs. A call anywhere else (in a condition,
//! behind `&&`, in a declaration's initialiser, in a `return`) runs on some of
//! the statement's paths only, and a mark ahead of the statement would claim
//! the value left on the paths where the call never ran.
//!
//! Such a move is marked where it happens: the argument `a` becomes
//! `{ flag = true; a }`, so the flag is set exactly when the argument is
//! evaluated, before the callee takes it. A raise in an argument evaluated
//! after it leaves the flag set over a value nobody took, which leaks and never
//! frees twice — the direction the statement-level mark errs in too.
//!
//! The walk stops at every nested block: its statements and its tail are
//! marked when `rewrite_block` reaches them.
//!
//! Entry: one statement or tail of the block being rewritten, with the flags its
//! declarations minted. Exit: every off-spine move of a flagged name sets the
//! flag at its argument.

use std::collections::HashSet;

use axle_hir::visitor::walk_hir_expr_mut;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind, HirVisitMut, LocalId,
    NodeBuilder,
};

use super::drop_flags::FlagState;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// Mark the off-spine moves of flagged names in `stmt`.
    pub(in super::super) fn flag_moves_in_place(&mut self, stmt: &mut HirStmt) {
        if self.drop_flags.is_idle() {
            return;
        }
        let spine = match &stmt.kind {
            HirStmtKind::Expression(expr) => self.call_moves.spine_calls(expr),
            _ => HashSet::new(),
        };
        let mut marker = InPlaceMarker {
            walker: self,
            spine,
        };
        marker.visit_stmt(stmt);
    }

    /// [`Self::flag_moves_in_place`] for a block's tail, whose spine
    /// `flag_moves_before` marks.
    pub(in super::super) fn flag_tail_moves_in_place(&mut self, tail: &mut HirExpr) {
        if self.drop_flags.is_idle() {
            return;
        }
        let spine = self.call_moves.spine_calls(tail);
        let mut marker = InPlaceMarker {
            walker: self,
            spine,
        };
        marker.visit_expr(tail);
    }

    /// `{ flag = true; arg }`, typed as `arg`.
    fn marked_argument(&mut self, flag: LocalId, arg: HirExpr) -> HirExpr {
        let span = arg.span;
        let ty = arg.ty.clone();
        let mark = self.flag_assignment(flag, FlagState::Set, span);
        let block = HirBlock::with_result(vec![mark], arg, span);
        self.build_expr(span, ty, HirExprKind::Block(Box::new(block)))
    }
}

/// The mutable walk over one statement, nested blocks excluded.
struct InPlaceMarker<'w, 'a> {
    walker: &'w mut Walker<'a>,
    /// The calls `flag_moves_before` already marks.
    spine: HashSet<HirNodeId>,
}

impl HirVisitMut for InPlaceMarker<'_, '_> {
    fn visit_block(&mut self, _block: &mut HirBlock) {}

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        if self.spine.contains(&expr.id) {
            return;
        }
        let flagged: Vec<(usize, LocalId)> = self
            .walker
            .call_moves
            .moved_argument_positions(expr)
            .into_iter()
            .filter_map(|(index, local)| self.walker.drop_flags.flag_of(local).map(|f| (index, f)))
            .collect();
        let HirExprKind::Call(call) = &mut expr.kind else {
            return;
        };
        for (index, flag) in flagged {
            let Some(arg) = call.args.get_mut(index) else {
                continue;
            };
            // A bare name: cloning it is the cost of building around it in place.
            *arg = self.walker.marked_argument(flag, arg.clone());
        }
    }
}
