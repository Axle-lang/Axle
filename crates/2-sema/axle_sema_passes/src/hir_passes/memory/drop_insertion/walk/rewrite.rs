//! The block walk: push a cleanup frame, rewrite each statement, and close the
//! frame with its fall-through releases.
//!
//! Entry: a block the walker reaches through [`HirStmtRewrite`]. Exit: the frame
//! this walk pushed is popped by `finalize_block_tail`, so the scope stack is as
//! deep as it was on entry. The per-statement routing is `walk::stmt`; the state
//! the walk threads is [`Walker`].

use std::mem;

use axle_hir::expr::{HirExpr, HirMatch};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::HirStmtRewrite;

use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::position::BlockPosition;

impl Walker<'_> {
    /// Open the frame of a block, and file the payloads its arm took.
    ///
    /// They belong to the block that is the arm: they are released where the arm ends,
    /// and a block nested in it never inherits them.
    fn open_block_frame(&mut self) {
        if self.exits.open().is_err() {
            self.report_drift();
        }
        self.departure_watch.enter_block();
        for local in mem::take(&mut self.pending_binders) {
            self.register_binder_cleanup(local);
        }
    }

    /// Rewrite the statements of a block whose tail is `tail`, in order.
    fn rewrite_statements(
        &mut self,
        stmts: Vec<HirStmt>,
        tail: Option<&HirExpr>,
        out: &mut Vec<HirStmt>,
    ) {
        let mut stmts = stmts.into_iter();
        while let Some(mut stmt) = stmts.next() {
            self.settle_exchange(&stmt, stmts.as_slice(), tail);
            self.hold_apart_ahead_of(&stmt, out);
            self.release_leaving_bindings_before(&stmt);
            let declared = match &stmt.kind {
                HirStmtKind::VariableDecl(decl) => Some(decl.local),
                _ => None,
            };

            self.reach_blocks_of(&mut stmt);
            // After the reach, so the mark blocks it builds are not walked again.
            self.flag_moves_in_place(&mut stmt);
            self.mark_foreign_branches(&mut stmt, out);
            self.rewrite_stmt(stmt, out);
            self.foreign_choice = None;
            self.watch_departing_binding(declared);
        }
    }

    /// Do for a tail what the statement walk does for a store and for a name handed to a
    /// callee: `if (c) { a = b; }` parks its store there.
    ///
    /// The order is load-bearing. The ledger learns of the move before the reclaim, which
    /// would otherwise release a buffer the name no longer holds.
    fn settle_tail_store(
        &mut self,
        tail: &mut HirExpr,
        position: BlockPosition,
        out: &mut Vec<HirStmt>,
    ) {
        let span = tail.span;

        // What leaves is marked ahead of the tail, which runs after every statement.
        self.flag_tail_moves_in_place(tail);
        self.mark_foreign_branches_of_store(tail, out);
        out.extend(self.flag_moves_before(tail, span));
        self.note_own_moves(tail);
        // The store may be where a value-less buffer acquires what it holds, and the
        // ledger move reads the release that files.
        self.claim_store_release(tail);
        self.defuse_realiased_assigns(tail);

        // What the store displaces.
        self.reclaim_reassigned_local(tail, span, out);
        self.flagged_store(tail, span, out);
        self.foreign_choice = None;
        self.carry_before_block_value_store(tail, span, out);
        self.handle_block_value_field_store(tail, out);

        // Read, the value of the block is the element: releasing its slot would free
        // what the reader receives.
        if position == BlockPosition::Statement {
            self.reclaim_element_store(tail, span, out);
        }
    }

    /// Lift a store parked in `block`'s tail into its statements when the
    /// statement walk owes it an epilogue. Left in the tail it would get none.
    fn settle_tail_stores(&self, block: &mut HirBlock) {
        block.settle_result_as_statement(|store| self.store_owes_an_epilogue(store));
    }

    /// `true` when the statement walk emits something around `store`.
    ///
    /// In the order the chain asks them:
    ///
    /// 1. a string accumulator's store;
    /// 2. a store after a release made elsewhere: into a name a `drop` released
    ///    or a call took by `own` (`bindings::hand_release`);
    /// 3. a store into a drop-flag candidate (`bindings::flagged_stores`);
    /// 4. a store the caller-owned parameter bookkeeping may give a release to;
    /// 5. a store that supersedes a shared handle, a shared field or an owned
    ///    field, whose old value is released;
    /// 6. a store into a field a struct literal carried, whose flag follows it
    ///    (`walk::carried_fields`);
    /// 7. a store that gives a handle away and clears it.
    ///
    /// Each owes a statement after the store's unwind snapshot, so none can be
    /// left in the block's tail.
    fn store_owes_an_epilogue(&self, store: &HirExpr) -> bool {
        self.string_accumulators.store_target(store).is_some()
            || self.store_follows_a_release_elsewhere(store)
            || self.store_targets_flag_candidate(store)
            || self.store_may_own_into_caller_owned(store)
            || self.superseding_shared_store(store).is_some()
            || self.superseded_shared_field(store).is_some()
            || self.displaces_owned_field_value(store)
            || self.writes_a_flagged_carried_field(store)
            || self.handle_stores.surrounds(store)
    }
}

impl HirStmtRewrite for Walker<'_> {
    /// Walk one block in a frame of its own.
    ///
    /// ```text
    ///  {                 open a frame, file what the arm took out of the scrutinee
    ///      statements    each one rewritten, then its own releases around it
    ///      tail          the bookkeeping of the store it may be
    ///  }                 the frame's releases, before or after the tail's value
    /// ```
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        let position = mem::replace(&mut self.block_position, BlockPosition::Statement);
        if position == BlockPosition::Statement {
            self.settle_tail_stores(block);
        }
        self.open_block_frame();

        let mut rewritten = Vec::with_capacity(block.stmts.len() + 2);
        let stmts = mem::take(&mut block.stmts);
        self.rewrite_statements(stmts, block.result.as_deref(), &mut rewritten);
        if let Some(tail) = block.result.as_mut() {
            self.release_leaving_bindings_before_tail(tail);
            self.reach_expr(tail, position);
            self.settle_tail_store(tail, position, &mut rewritten);
        }
        self.finalize_block_tail(block, &mut rewritten);

        block.stmts = rewritten;
        self.departure_watch.leave_block();
        self.block_position = position;
    }

    /// A store that supersedes a counted value takes a path of its own, which
    /// still marks the doors on its spine ahead of it: a flagged name leaving
    /// there is a door the planner counted.
    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            if let Some(local) = self.superseding_shared_store(expr) {
                out.extend(self.flag_moves_before(expr, stmt.span));
                self.release_superseded_shared(local, stmt, out);
                return;
            }
            if let Some(held) = self.superseded_shared_field(expr) {
                out.extend(self.flag_moves_before(expr, stmt.span));
                self.release_superseded_shared_field(held, stmt, out);
                return;
            }
        }
        self.handle_accumulator_stmt(stmt, out);
    }

    /// The visitor asks this of a `match` it finds inside a value, so its arms are
    /// values. One whose value is dropped is reached by `reach_discarded_expr`.
    fn rewrite_match(&mut self, choice: &mut HirMatch) {
        self.reach_match(choice, BlockPosition::Value);
    }
}
