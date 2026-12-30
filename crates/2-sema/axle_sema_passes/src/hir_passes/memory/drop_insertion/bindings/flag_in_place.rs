//! A flagged name leaving through a door anywhere but the spine of an
//! expression statement or a block's tail is marked at the door's operand.
//!
//! The spine of an expression is the set of doors it passes whenever it runs
//! (`DepartureDoors::spine_nodes`): its own call, store or allocation, a door
//! nested in their operands or in an operand of a non-short-circuit operator,
//! the future an `await` waits on. A door in a condition or behind `&&` is off
//! it.
//!
//! `flag_moves_before` marks the spine of an expression statement and of a
//! block's tail with `flag = true;` written ahead of it. A `let` initialiser
//! and a `return` value have a spine too — the candidate scan counts a move
//! there as unconditional at its depth — but nothing marks ahead of those
//! statements, so their doors are marked here, with every door off a spine. A
//! mark ahead of a statement for a door off its spine would claim the value
//! left on the paths where the door was never reached. So would one for a name
//! only a branch of the operand yields: `h.f = c ? a : make()` is marked in that
//! branch, `h.f = c ? { flag = true; a } : make()`.
//!
//! Such a departure is marked where it happens: the operand `a` becomes
//! `{ flag = true; a }`, so the flag is set exactly when the operand is
//! evaluated, before the door takes it. A raise in an operand evaluated after
//! it finds the flag set over a value nobody took, as one does behind the
//! statement-level mark: its edge clears the flag (`unwind::still_owned`).
//!
//! The walk stops at every nested block: its statements and its tail are
//! marked when `rewrite_block` reaches them.
//!
//! Entry: one statement or tail of the block being rewritten, with the flags its
//! declarations minted. Exit: every door of a flagged name `flag_moves_before`
//! does not mark sets the flag at its operand, and is counted as reached.

use std::collections::HashSet;

use axle_hir_core::ids::HirNodeId;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::walk_hir_expr_mut;
use axle_hir::visitor::HirVisitMut;

use super::departure_doors::{DepartureDoors, Door, Passage};
use super::split_store::DepartureMark;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl<'a> Walker<'a> {
    /// The doors of this body, those the plan was made from.
    pub(in super::super) fn departure_doors(&self) -> DepartureDoors<'_> {
        self.tables.departure_doors(Some(&self.placed_in_slots))
    }

    /// Mark the moves of flagged names in `stmt` that no mark ahead of it
    /// covers: all of them, unless `stmt` is an expression statement.
    pub(in super::super) fn flag_moves_in_place(&mut self, stmt: &mut HirStmt) {
        if self.drop_flags.is_idle() {
            return;
        }
        let spine = match &stmt.kind {
            HirStmtKind::Expression(expr) => self.departure_doors().spine_nodes(expr),
            // Nothing marks ahead of these: a `let` initialiser, a returned or
            // thrown value, a condition, a loop header and every nested
            // statement are marked in place, door by door.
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
            | HirStmtKind::LeaveTry(_)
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
            spine: Spine { nodes: spine },
        };
        marker.visit_stmt(stmt);
    }

    /// [`Self::flag_moves_in_place`] for a block's tail, whose spine
    /// `flag_moves_before` marks.
    pub(in super::super) fn flag_tail_moves_in_place(&mut self, tail: &mut HirExpr) {
        if self.drop_flags.is_idle() {
            return;
        }
        let spine = self.departure_doors().spine_nodes(tail);
        let mut marker = InPlaceMarker {
            walker: self,
            spine: Spine { nodes: spine },
        };
        marker.visit_expr(tail);
    }

    /// `{ <mark>; operand }`, typed as `operand`.
    fn marked_operand(&mut self, mark: DepartureMark, operand: HirExpr) -> HirExpr {
        let mark = self.departure_mark_stmt(mark, operand.span);
        self.preceded_by(mark, operand)
    }

    /// `{ first; value }`, typed as `value`.
    pub(in super::super) fn preceded_by(&mut self, first: HirStmt, value: HirExpr) -> HirExpr {
        let span = value.span;
        let ty = value.ty.clone();
        let block = HirBlock::with_result(vec![first], value, span);
        self.build_expr(span, ty, HirExprKind::Block(Box::new(block)))
    }

    /// Count `door` as reached and, when its name has a flag, set it at the
    /// door's operand in `node`.
    fn mark_door_in_place(&mut self, node: &mut HirExpr, door: Door) {
        self.drop_flags.door_marks_mut().note_reached(door);
        let Some(mark) = self.departure_mark_of(door.local) else {
            return;
        };
        let Some(operand) = door.operand_to_replace(node) else {
            return;
        };
        // The operand is cloned so the marked form can be built around it in place.
        let marked = self.marked_operand(mark, operand.clone());
        *operand = marked;
    }
}

/// The nodes `flag_moves_before` marks ahead of the statement.
struct Spine {
    nodes: HashSet<HirNodeId>,
}

impl Spine {
    /// `true` when `node` is one of them, so the mark ahead of the statement
    /// already covers it.
    ///
    /// An id that names no single node answers `false`, and the spine never
    /// holds one: every node no minter issued shares it, so a door off the
    /// spine could pass for one on it. The two errors are not alike. A spine
    /// door marked again sets a flag that is already set; an off-spine door
    /// left unmarked keeps the flag down while its new holder takes the value,
    /// and the exit releases it a second time.
    fn covers(&self, node: &HirExpr) -> bool {
        node.id.names_one_node() && self.nodes.contains(&node.id)
    }
}

/// The mutable walk over one statement, nested blocks excluded.
struct InPlaceMarker<'w, 'a> {
    walker: &'w mut Walker<'a>,
    /// The nodes `flag_moves_before` already marks.
    spine: Spine,
}

impl HirVisitMut for InPlaceMarker<'_, '_> {
    fn visit_block(&mut self, _block: &mut HirBlock) {}

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let marked_ahead = self.spine.covers(expr);
        for door in self.walker.departure_doors().at(expr) {
            match (marked_ahead, door.passage) {
                (true, Passage::Always) => {}
                (true, Passage::OnItsBranch) | (false, _) => {
                    self.walker.mark_door_in_place(expr, door);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirCallExpr, HirCallTarget};

    use super::*;

    /// The id of the call the mark ahead of the statement covers.
    const SPINE_CALL: HirNodeId = HirNodeId::new(7);

    fn call_with_id(id: HirNodeId) -> HirExpr {
        HirExpr::new(
            id,
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(axle_hir_core::ids::FunctionId::new(0)),
                args: vec![],
                callee_span: Span::new(0, 1),
                effect: Default::default(),
            }),
        )
    }

    #[test]
    fn test_spine_covers_a_call_it_names() {
        let spine = Spine {
            nodes: HashSet::from([SPINE_CALL]),
        };
        assert!(spine.covers(&call_with_id(SPINE_CALL)));
        assert!(!spine.covers(&call_with_id(HirNodeId::new(8))));
    }

    #[test]
    fn test_spine_never_covers_a_call_whose_id_names_no_single_node() {
        let spine = Spine {
            nodes: HashSet::from([HirNodeId::SYNTHETIC, SPINE_CALL]),
        };
        assert!(
            !spine.covers(&call_with_id(HirNodeId::SYNTHETIC)),
            "a synthesised call off the spine would pass for the spine call sharing its id, \
             and its argument would leave with the flag down"
        );
    }
}
