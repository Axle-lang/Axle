//! The statements a launch handle's store adds around itself.
//!
//! A handle stored into a place has a new owner, and the cancel the frame owes
//! it at every exit must not reach that owner's row. The store therefore clears
//! the local (`x = NO_TASK_HANDLE`): `axle_coro_cancel` finds no row for it, so
//! the exit cancel is a no-op on a path that gave the handle away and abandons
//! the task on a path that did not. Overwriting a handle, with a new launch or a copy of
//! another handle, cancels the old one first, for the same reason.
//!
//! Entry: the handles `handles::abandoned::HandleStoreScan` found stored once,
//! those `handles::relaunched::RelaunchScan` found with no other name, and those it
//! found with one that dies beside them. Exit:
//! every such store has been followed by its clearing statement, which
//! [`Walker::audit_hand_overs`] verifies.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use axle_common::abi;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::build::{HeldValue, NodeBuilder, Release};
use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};

use super::abandoned::{HandleMove, HandleStoreScan};
use super::relaunched::RelaunchScan;
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// The launch handles the walk emits statements around: those one store hands
/// over, with how often the walk has cleared each, and those a launch overwrites.
///
/// Keyed in id order, so the audit reports the handles it faults in an order
/// that does not depend on hashing.
#[derive(Default)]
pub(in super::super) struct HandleStores {
    /// The handles whose one store gives them away.
    handed_over: BTreeSet<LocalId>,
    /// How many stores of each handle the walk has followed with a clearing.
    cleared: BTreeMap<LocalId, usize>,
    /// The handles no other name holds when a store overwrites them.
    solely_owned: HashSet<LocalId>,
    /// The handles copied over another one whose name ends with theirs.
    copied: BTreeSet<LocalId>,
}

impl HandleStores {
    /// The handles of `f` a launch mints and one store hands over, and those a
    /// later store may cancel first.
    pub(in super::super) fn of(f: &HirFunction) -> Self {
        let relaunches = RelaunchScan::of(f);
        Self {
            solely_owned: relaunches.solely_owned_handles(),
            copied: relaunches.copied_handles(),
            ..Self::expecting(HandleStoreScan::handed_over_once(f))
        }
    }

    /// The handles `handed_over`, each to be cleared after its one store.
    pub(super) fn expecting(handed_over: impl IntoIterator<Item = LocalId>) -> Self {
        Self {
            handed_over: handed_over.into_iter().collect(),
            ..Self::default()
        }
    }

    /// Every handle this pass clears.
    pub(in super::super) fn handles(&self) -> impl Iterator<Item = LocalId> + '_ {
        self.handed_over.iter().copied()
    }

    /// Every handle the frame gives up at each exit. A name that still holds its task
    /// there is the last one: a store clears the local it reads, and a copy ends with
    /// its source.
    pub(in super::super) fn given_up_at_exit(&self) -> impl Iterator<Item = LocalId> + '_ {
        self.handles().chain(self.copied.iter().copied())
    }

    /// Whether `local` is a handle this pass clears.
    pub(in super::super) fn tracks(&self, local: LocalId) -> bool {
        self.handed_over.contains(&local)
    }

    /// The tracked handle `expr` stores into a place.
    pub(super) fn stored_by(&self, expr: &HirExpr) -> Option<LocalId> {
        expr.local_stored_into_place()
            .filter(|local| self.tracks(*local))
    }

    /// The handle `expr` overwrites, when this frame alone owes the task it displaces.
    pub(super) fn displaced_by(&self, expr: &HirExpr) -> Option<LocalId> {
        let solely_owned = |local: &LocalId| self.solely_owned.contains(local);
        match expr.local_overwritten_by_launch() {
            Some(local) => Some(local).filter(|l| self.tracks(*l) || solely_owned(l)),
            None => expr
                .handle_copy()
                .map(|copy| copy.target)
                .filter(solely_owned),
        }
    }

    /// Whether `expr` is a store the walk emits statements around.
    pub(in super::super) fn surrounds(&self, expr: &HirExpr) -> bool {
        self.stored_by(expr)
            .or_else(|| self.displaced_by(expr))
            .is_some()
    }

    /// Record that one store of `local` has been followed by its clearing.
    pub(super) fn note_cleared(&mut self, local: LocalId) {
        *self.cleared.entry(local).or_default() += 1;
    }

    /// The handles whose one store was not cleared exactly once: a store in a
    /// position the walk never reached would leave the local owned while another
    /// place holds the handle, and the exit cancel would abandon a task that
    /// place still awaits.
    pub(super) fn unmatched(&self) -> impl Iterator<Item = LocalId> + '_ {
        self.handles()
            .filter(|local| self.cleared.get(local) != Some(&1))
    }
}

/// The statements emitted around one statement that moves a task handle.
#[derive(Default)]
pub(in super::super) struct AroundStatement {
    /// Cancels the old handle before a store overwrites it.
    pub(in super::super) before: Option<HirStmt>,
    /// Clears the local after a store gave its handle to another owner.
    pub(in super::super) after: Option<HirStmt>,
}

impl Walker<'_> {
    /// The statements to emit around `expr`: a store of a tracked handle into a
    /// place gets the local cleared after it, and a store that overwrites one
    /// gets the old handle cancelled before it. Anything else gets nothing.
    pub(in super::super) fn around_hand_over(
        &mut self,
        expr: &HirExpr,
        span: Span,
    ) -> AroundStatement {
        if let Some(local) = self.handle_stores.stored_by(expr) {
            self.handle_stores.note_cleared(local);
            return AroundStatement {
                before: None,
                after: Some(self.clear_handle(local, span)),
            };
        }

        if let Some(local) = self.handle_stores.displaced_by(expr) {
            return self.cancel_displaced_handle(local, span);
        }
        AroundStatement::default()
    }

    /// The type of `local`, or `None` once the missing entry is reported.
    fn type_of_tracked_local(&mut self, local: LocalId) -> Option<HirType> {
        let ty = self.local_tys.get(&local).cloned();
        if ty.is_none() {
            self.errors.push(SemanticError::cleanup_local_type_missing(
                local,
                self.fn_span,
            ));
        }
        ty
    }

    /// `let displaced = g; g = <launch>; cancel(displaced);` — the old handle is
    /// cancelled only once the new launch has been evaluated. A right-hand side
    /// that raises, with a local `catch` handling it, must leave `g` naming the
    /// task it named before, not a cancelled one the handler could store or await.
    fn cancel_displaced_handle(&mut self, local: LocalId, span: Span) -> AroundStatement {
        let Some(ty) = self.type_of_tracked_local(local) else {
            return AroundStatement::default();
        };

        let current = self.build_expr(span, ty.clone(), HirExprKind::Local(local));
        let (displaced, hold) = self.hoist_into_temp(current, span);
        let handle = self.build_expr(span, ty, HirExprKind::Local(displaced));
        AroundStatement {
            before: Some(hold),
            after: Some(Release::Task.statement_over(HeldValue::unproven(handle), self, span)),
        }
    }

    /// `local = <no task>;` — the handle given away is no longer this frame's.
    fn clear_handle(&mut self, local: LocalId, span: Span) -> HirStmt {
        let Some(ty) = self.type_of_tracked_local(local) else {
            return HirStmt::new(HirStmtKind::Error, span);
        };

        // An integer literal on purpose: a `Future<T>` is the `i64` registry
        // index of its task, and the literal lowering accepts integer types
        // only, so the value carries `i64` while the assignment keeps the
        // handle's own type.
        let none = self.build_expr(
            span,
            HirType::I64,
            HirExprKind::IntLiteral(i128::from(abi::NO_TASK_HANDLE)),
        );
        let assign = self.build_expr(
            span,
            ty,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(local),
                value: Box::new(none),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), span)
    }

    /// Report each handle of `f` whose stores the walk did not all clear, once,
    /// by name.
    pub(in super::super) fn audit_hand_overs(&mut self, f: &HirFunction) {
        let unmatched: Vec<LocalId> = self.handle_stores.unmatched().collect();
        for local in unmatched {
            let Some(handle) = f.local(local) else {
                self.errors.push(SemanticError::cleanup_local_type_missing(
                    local,
                    self.fn_span,
                ));
                continue;
            };
            self.errors.push(SemanticError::handle_store_not_cleared(
                &handle.name,
                self.fn_span,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
    use axle_hir_core::verdict::LentArguments;

    use axle_hir::expr::HirCoroCreate;
    use axle_hir::program::HirLocal;
    use axle_hir::stmt::HirBlock;
    use axle_hir::visitor::HirStmtRewrite;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::position::BlockPosition;
    use crate::hir_passes::memory::drop_insertion::test_support::{local_operand, with_walker};

    const FIRST: LocalId = LocalId::new(1);
    const SECOND: LocalId = LocalId::new(2);

    /// The node id of the hand-built store; any id the walk has not minted.
    const STORE_NODE: HirNodeId = HirNodeId::new(100);

    /// The local the pointee store below writes through.
    const POINTER_SLOT: LocalId = LocalId::new(9);

    /// A block whose tail is `*p = first`, the shape `if (c) { *p = g; }` leaves.
    fn block_ending_in_a_store() -> HirBlock {
        let store = HirExpr::new(
            STORE_NODE,
            Span::new(0, 1),
            HirType::I64,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Deref(Box::new(local_operand(POINTER_SLOT))),
                value: Box::new(local_operand(FIRST)),
            }),
        );
        HirBlock::with_result(Vec::new(), store, Span::new(0, 1))
    }

    /// A tail store of a tracked handle is lifted into the statements, where the
    /// walk clears the local after it: the store and its clearing, no tail.
    #[test]
    fn test_rewrite_block_statement_position_lifts_a_tail_handle_store() {
        let mut block = block_ending_in_a_store();
        let errors = with_walker(|w| {
            w.handle_stores = HandleStores::expecting([FIRST]);
            w.local_tys.insert(FIRST, HirType::I64);
            w.rewrite_block(&mut block);
            assert_eq!(w.handle_stores.unmatched().count(), 0);
        });
        assert!(errors.is_empty(), "{errors:?}");
        assert!(block.result.is_none());
        assert_eq!(block.stmts.len(), 2, "the store, then the clearing");
    }

    /// In value position the tail is the block's value and an assignment is
    /// typed by its target: lifting the store would leave the block with none.
    /// The store stays where it is, which is why the scan refuses it there.
    #[test]
    fn test_rewrite_block_value_position_keeps_the_tail_store() {
        let mut block = block_ending_in_a_store();
        with_walker(|w| {
            w.handle_stores = HandleStores::expecting([FIRST]);
            w.local_tys.insert(FIRST, HirType::I64);
            w.block_position = BlockPosition::Value;
            w.rewrite_block(&mut block);
        });
        assert!(block.result.is_some(), "the block's value must survive");
        assert!(block.stmts.is_empty());
    }

    /// `first = <launch>` where `first` is a `Future<i32>` handle.
    fn relaunch_of_first() -> HirExpr {
        let future = HirType::Future(Box::new(HirType::I32));
        let launch = HirExpr::new(
            STORE_NODE,
            Span::new(0, 1),
            future.clone(),
            HirExprKind::CoroCreate(HirCoroCreate {
                resume: FunctionId::new(0),
                frame_type: TypeId::new(1),
                args: Vec::new(),
                lent_arguments: LentArguments::default(),
            }),
        );
        HirExpr::new(
            STORE_NODE,
            Span::new(0, 1),
            future,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(FIRST),
                value: Box::new(launch),
            }),
        )
    }

    /// A relaunch holds the old handle in a temp before the statement and
    /// cancels *that* temp after it: the new launch is evaluated while `first`
    /// still names the old task, so a right-hand side that raises leaves it
    /// uncancelled. Cancelling `first` before the statement is the order this
    /// pins against.
    #[test]
    fn test_around_hand_over_relaunch_cancels_the_displaced_handle_after_the_launch() {
        let relaunch = relaunch_of_first();
        let mut around = None;
        let errors = with_walker(|w| {
            w.handle_stores = HandleStores::expecting([FIRST]);
            w.local_tys
                .insert(FIRST, HirType::Future(Box::new(HirType::I32)));
            around = Some(w.around_hand_over(&relaunch, Span::new(0, 1)));
        });
        assert!(errors.is_empty(), "{errors:?}");
        let around = around.expect("the walker closure ran");
        let Some(HirStmtKind::VariableDecl(hold)) = around.before.map(|s| s.kind) else {
            panic!("the old handle must be held before the statement");
        };
        assert!(matches!(
            hold.init.as_ref().map(|init| &init.kind),
            Some(HirExprKind::Local(local)) if *local == FIRST
        ));
        let Some(HirStmtKind::CancelFutureHandle { handle }) = around.after.map(|s| s.kind) else {
            panic!("the displaced handle must be cancelled after the statement");
        };
        assert!(
            matches!(handle.kind, HirExprKind::Local(local) if local == hold.local),
            "the cancel names the held temp, not the local the launch overwrites"
        );
    }

    /// The clearing value is an `i64` integer literal assigned to a handle
    /// local typed `Future<T>`: codegen's literal lowering takes integer types
    /// only, and a handle is an `i64` index.
    #[test]
    fn test_clear_handle_assigns_an_integer_literal_to_the_future_local() {
        let future = HirType::Future(Box::new(HirType::I32));
        let mut cleared = None;
        let errors = with_walker(|w| {
            w.local_tys.insert(FIRST, future.clone());
            cleared = Some(w.clear_handle(FIRST, Span::new(0, 1)));
        });
        assert!(errors.is_empty(), "{errors:?}");
        let Some(HirStmtKind::Expression(assign)) = cleared.map(|s| s.kind) else {
            panic!("the clearing is an expression statement");
        };
        assert_eq!(assign.ty, future, "the assignment keeps the handle's type");
        let HirExprKind::Assign(inner) = assign.kind else {
            panic!("the clearing is an assignment");
        };
        assert_eq!(inner.value.ty, HirType::I64);
        assert!(matches!(
            inner.value.kind,
            HirExprKind::IntLiteral(value) if value == i128::from(abi::NO_TASK_HANDLE)
        ));
    }

    fn named(id: LocalId, name: &str) -> HirLocal {
        HirLocal {
            id,
            name: name.into(),
            ..Default::default()
        }
    }

    /// A store the walk followed with its clearing is matched; one it never
    /// reached is not, and only that one is reported.
    #[test]
    fn test_handle_stores_unmatched_names_only_the_handle_left_uncleared() {
        let mut stores = HandleStores::expecting([FIRST, SECOND]);
        stores.note_cleared(FIRST);
        assert_eq!(stores.unmatched().collect::<Vec<_>>(), vec![SECOND]);
    }

    /// Every store cleared: nothing to report.
    #[test]
    fn test_handle_stores_unmatched_is_empty_when_every_store_is_cleared() {
        let mut stores = HandleStores::expecting([FIRST, SECOND]);
        stores.note_cleared(FIRST);
        stores.note_cleared(SECOND);
        assert_eq!(stores.unmatched().count(), 0);
    }

    /// A handle the scan counted a store of and the walk never cleared is
    /// faulty even when another handle was cleared twice: the counts are per
    /// handle, not pooled.
    #[test]
    fn test_handle_stores_unmatched_counts_per_handle_not_in_total() {
        let mut stores = HandleStores::expecting([FIRST, SECOND]);
        stores.note_cleared(FIRST);
        stores.note_cleared(FIRST);
        assert_eq!(
            stores.unmatched().collect::<Vec<_>>(),
            vec![FIRST, SECOND],
            "a surplus clearing of one handle must not pay for a missing one"
        );
    }

    /// One diagnostic per faulty handle, carrying its name, in id order.
    #[test]
    fn test_audit_hand_overs_reports_one_diagnostic_per_uncleared_handle_by_name() {
        let f = HirFunction {
            locals: vec![named(FIRST, "first"), named(SECOND, "second")],
            ..Default::default()
        };
        let errors = with_walker(|w| {
            w.handle_stores = HandleStores::expecting([FIRST, SECOND]);
            w.audit_hand_overs(&f);
        });
        assert_eq!(errors.len(), 2);
        assert!(errors[0].message.contains("`first`"), "{}", errors[0]);
        assert!(errors[1].message.contains("`second`"), "{}", errors[1]);
    }

    /// A walk that cleared every store leaves the audit silent.
    #[test]
    fn test_audit_hand_overs_is_silent_when_every_store_was_cleared() {
        let f = HirFunction::default();
        let errors = with_walker(|w| {
            w.handle_stores = HandleStores::expecting([FIRST]);
            w.handle_stores.note_cleared(FIRST);
            w.audit_hand_overs(&f);
        });
        assert!(errors.is_empty(), "{errors:?}");
    }
}
