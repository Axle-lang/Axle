//! A flagged name handed on anywhere but the spine of an expression statement
//! or a block's tail is marked at the argument.
//!
//! The spine of an expression is the set of calls it evaluates whenever it runs
//! (`CallMoves::spine_moves`): its own call, a call nested in its arguments or
//! in an operand of a non-short-circuit operator, the call a store keeps. A call
//! in a condition or behind `&&` is off it, and runs on some paths only.
//!
//! `flag_moves_before` marks the spine of an expression statement and of a
//! block's tail with `flag = true;` written ahead of it. A `let` initialiser
//! and a `return` value have a spine too — the candidate scan counts a move
//! there as unconditional at its depth — but nothing marks ahead of those
//! statements, so their moves are marked here, with every move off a spine. A
//! mark ahead of a statement for a call off its spine would claim the value
//! left on the paths where the call never ran.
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
//! declarations minted. Exit: every move of a flagged name `flag_moves_before`
//! does not mark sets the flag at its argument.

use std::collections::HashSet;

use axle_hir::visitor::walk_hir_expr_mut;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind, HirVisitMut, LocalId,
    NodeBuilder,
};

use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// Mark the moves of flagged names in `stmt` that no mark ahead of it
    /// covers: all of them, unless `stmt` is an expression statement.
    pub(in super::super) fn flag_moves_in_place(&mut self, stmt: &mut HirStmt) {
        if self.drop_flags.is_idle() {
            return;
        }
        let spine = match &stmt.kind {
            HirStmtKind::Expression(expr) => self.call_moves.spine_calls(expr),
            // Nothing marks ahead of these: a `let` initialiser, a returned or
            // thrown value, a condition, a loop header and every nested
            // statement are marked in place, call by call.
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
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
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::Error => HashSet::new(),
        };
        let mut marker = InPlaceMarker {
            walker: self,
            spine: Spine { calls: spine },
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
            spine: Spine { calls: spine },
        };
        marker.visit_expr(tail);
    }

    /// `{ flag = true; arg }`, typed as `arg`.
    fn marked_argument(&mut self, flag: LocalId, arg: HirExpr) -> HirExpr {
        let span = arg.span;
        let ty = arg.ty.clone();
        let mark = self.departure_mark(flag, span);
        let block = HirBlock::with_result(vec![mark], arg, span);
        self.build_expr(span, ty, HirExprKind::Block(Box::new(block)))
    }
}

/// The calls `flag_moves_before` marks ahead of the statement.
struct Spine {
    calls: HashSet<HirNodeId>,
}

impl Spine {
    /// `true` when `call` is one of them, so the mark ahead of the statement
    /// already covers it.
    ///
    /// An id that names no single node answers `false`: every node no minter
    /// issued shares it, so a call off the spine could pass for one on it. The
    /// two errors are not alike. A spine call marked again sets a flag that is
    /// already set; an off-spine call left unmarked keeps the flag down while
    /// its callee takes the value, and the exit releases it a second time.
    fn covers(&self, call: &HirExpr) -> bool {
        call.id.names_one_node() && self.calls.contains(&call.id)
    }
}

/// The mutable walk over one statement, nested blocks excluded.
struct InPlaceMarker<'w, 'a> {
    walker: &'w mut Walker<'a>,
    /// The calls `flag_moves_before` already marks.
    spine: Spine,
}

impl HirVisitMut for InPlaceMarker<'_, '_> {
    fn visit_block(&mut self, _block: &mut HirBlock) {}

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        if self.spine.covers(expr) {
            return;
        }
        let flagged: Vec<(usize, LocalId)> = self
            .walker
            .call_moves
            .moved_argument_positions(expr)
            .into_iter()
            .filter_map(|(index, local)| self.walker.flag_of(local).map(|f| (index, f)))
            .collect();
        let HirExprKind::Call(call) = &mut expr.kind else {
            return;
        };
        for (index, flag) in flagged {
            let Some(arg) = call.args.get_mut(index) else {
                continue;
            };
            // The argument is cloned so the marked form can be built around it in place.
            *arg = self.walker.marked_argument(flag, arg.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirCallExpr, HirCallTarget, HirType};

    use super::*;

    /// The id of the call the mark ahead of the statement covers.
    const SPINE_CALL: HirNodeId = HirNodeId::new(7);

    fn call_with_id(id: HirNodeId) -> HirExpr {
        HirExpr::new(
            id,
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(axle_hir::FunctionId::new(0)),
                args: vec![],
                callee_span: Span::new(0, 1),
                effect: Default::default(),
            }),
        )
    }

    #[test]
    fn test_spine_covers_a_call_it_names() {
        let spine = Spine {
            calls: HashSet::from([SPINE_CALL]),
        };
        assert!(spine.covers(&call_with_id(SPINE_CALL)));
        assert!(!spine.covers(&call_with_id(HirNodeId::new(8))));
    }

    #[test]
    fn test_spine_never_covers_a_call_whose_id_names_no_single_node() {
        let spine = Spine {
            calls: HashSet::from([HirNodeId::SYNTHETIC, SPINE_CALL]),
        };
        assert!(
            !spine.covers(&call_with_id(HirNodeId::SYNTHETIC)),
            "a synthesised call off the spine would pass for the spine call sharing its id, \
             and its argument would leave with the flag down"
        );
    }
}
