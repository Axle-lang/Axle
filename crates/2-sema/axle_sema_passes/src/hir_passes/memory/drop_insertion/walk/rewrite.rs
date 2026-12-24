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
use axle_hir::visitor;
use axle_hir::visitor::HirStmtRewrite;

use super::block_tail::ArmPosition;
use super::walker::{BlockPosition, Walker};

impl Walker<'_> {
    /// Run `reach` with every block it enters read as a value position — the
    /// blocks [`visitor::rewrite_value_blocks`] diverts to `rewrite_block`.
    pub(super) fn reaching_value_blocks(&mut self, reach: impl FnOnce(&mut Self)) {
        let outer = mem::replace(&mut self.block_position, BlockPosition::Value);
        reach(self);
        self.block_position = outer;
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
    /// Scope-managing block walk: push a cleanup frame, rewrite each
    /// statement, then append fall-through decs (LIFO) for every
    /// binding the frame owns — unless the block ends on a terminator
    /// (a trailing dec after `return` / `throw` / `break` / `continue`
    /// would be unreachable IR).
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        let position = mem::replace(&mut self.block_position, BlockPosition::Statement);
        if position == BlockPosition::Statement {
            self.settle_tail_stores(block);
        }
        if self.exits.open().is_err() {
            self.report_drift();
        }
        self.departure_watch.enter_block();
        // An arm body's binders are filed in the frame of the block that is
        // the arm: the release runs at the arm's end, where the binder is live,
        // and a nested block below never inherits it.
        for local in mem::take(&mut self.pending_binders) {
            self.register_binder_cleanup(local);
        }

        let mut rewritten: Vec<HirStmt> = Vec::with_capacity(block.stmts.len() + 2);
        let mut stmts = mem::take(&mut block.stmts).into_iter();
        while let Some(mut stmt) = stmts.next() {
            self.settle_exchange(&stmt, stmts.as_slice(), block.result.as_deref());
            self.hold_apart_ahead_of(&stmt, &mut rewritten);
            self.release_leaving_bindings_before(&stmt);
            let declared = match &stmt.kind {
                HirStmtKind::VariableDecl(decl) => Some(decl.local),
                _ => None,
            };
            // Reach the value-position blocks (a `match` arm body, a block
            // expression) that `walk_stmt_rewrite` skips, so their owning
            // bindings get scope-exit cleanup. Each is rewritten through its own
            // pushed scope frame, so the enclosing stack is undisturbed.
            self.reach_blocks_of(&mut stmt);
            // After the reach, so the mark blocks it builds are not walked again.
            self.flag_moves_in_place(&mut stmt);
            self.mark_foreign_branches(&mut stmt, &mut rewritten);
            self.rewrite_stmt(stmt, &mut rewritten);
            self.foreign_choice = None;
            self.watch_departing_binding(declared);
        }
        if let Some(result) = block.result.as_ref() {
            self.release_leaving_bindings_before_tail(result);
        }
        // The tail result may itself host a value-position block
        // (`fn f() { … match k { … } }`); clean those arm bodies too. The
        // enclosing-binding hoist for the result is handled by
        // `finalize_block_tail`. In statement position the result is dropped,
        // so a trailing `match` keeps its arms in statement position too.
        if let Some(result) = block.result.as_mut() {
            match position {
                BlockPosition::Statement => self.reach_discarded_expr(result),
                BlockPosition::Value => {
                    self.reaching_value_blocks(|walker| {
                        visitor::rewrite_value_blocks(walker, result);
                    });
                }
            }
        }

        // A tail-position store parks its value in `result`, where `walk::stmt`
        // never sees it (`if (cond) { a = c; }`), so the ledger move and the
        // reclaim are owed here too. The order is load-bearing: a reclaim
        // without the move double-releases a buffer the name no longer holds.
        if let Some(result) = block.result.as_mut() {
            let tail_span = result.span;
            // A tail that hands a name to a callee is read as a statement is: the
            // pre-walk counted it on a spine, so the walk must note it. A flagged
            // name is marked ahead of the tail, which runs after every statement.
            self.flag_tail_moves_in_place(result);
            self.mark_foreign_branches_of_store(result, &mut rewritten);
            let marks = self.flag_moves_before(result, tail_span);
            rewritten.extend(marks);
            self.note_own_moves(result);
            // A branch that ends on `a = v` parks it in the block's result, so
            // the statement walk never sees the store: file the acquisition it
            // hands a value-less buffer here, before the ledger move.
            self.claim_store_release(result);
            self.defuse_realiased_assigns(result);
            self.reclaim_reassigned_local(result, tail_span, &mut rewritten);
            self.flagged_store(result, tail_span, &mut rewritten);
            self.foreign_choice = None;
            self.carry_before_block_value_store(result, tail_span, &mut rewritten);
            self.handle_block_value_field_store(result, &mut rewritten);
            // A statement block's tail is discarded, so an element store parked
            // there owes the same release the statement arm emits. A value
            // block's tail is consumed by its caller, and releasing the slot
            // would free what that caller receives.
            if position == BlockPosition::Statement {
                self.reclaim_element_store(result, tail_span, &mut rewritten);
            }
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

    /// A `match` in value position: the scrutinee and the guards are read, each
    /// arm body is a value. An arm whose pattern bound a stamped payload binder
    /// gets a block it did not have, so the binder's release has a scope to run
    /// at — the `pending_binders` seam `rewrite_block` drains.
    fn rewrite_match(&mut self, m: &mut HirMatch) {
        self.reaching_value_blocks(|walker| {
            visitor::rewrite_value_blocks(walker, &mut m.scrutinee);
        });
        for arm in &mut m.arms {
            visitor::rewrite_pattern_value_blocks(self, &mut arm.pattern);
            if let Some(guard) = arm.guard.as_mut() {
                self.reaching_value_blocks(|walker| visitor::rewrite_value_blocks(walker, guard));
            }
            let span = arm.span;
            self.rewrite_arm_body(&mut arm.body, &arm.pattern, span, ArmPosition::Value);
        }
    }
}
