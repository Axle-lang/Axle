//! The fall-through exit of a block: what its frame owes when control
//! reaches the closing brace, and where the block's value is computed
//! relative to that.
//!
//! Split from `walk::walker_ops` because the question here is a
//! different one: `walker_ops` answers *which* entries an exit emits,
//! this module answers *when* the tail value is bound so those entries
//! can run after it. Entry invariant: the block's statements are already
//! rewritten and this block's frame is still pushed. Exit: the frame is
//! popped and every entry it owed is in `rewritten`.
//!
//! A `block.result` runs after the block's statements, hence after any entry
//! appended to them; when an entry could free what it reads, it is hoisted.
//!
//! Second responsibility: `reach_blocks_of` / `reach_discarded_expr` decide
//! whether the blocks nested in a statement or a tail are walked as statements
//! (their value is dropped) or as values, because the lift of a tail store
//! depends on it. [`DiscardedShape`] is that rule, read by the walk and by the
//! launch-handle store scan that has to count the stores the walk lifts.

use std::collections::HashSet;
use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirMatch};
use axle_hir::pattern::HirPattern;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::HirStmtRewrite;

use super::terminates;
use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::ledger::scope::{CleanupEntry, ExitEdge};

/// Whether the value a `match` arm produces is read.
///
/// An arm's tail is a value under `let r = match …` / `return match …`, and a
/// statement under `match …;` — the same distinction [`DiscardedShape`] makes
/// for a block, carried into the arm walker so an arm body's tail store is
/// lifted exactly where the enclosing block would lift it.
#[derive(Clone, Copy, Debug)]
pub(in super::super) enum ArmPosition {
    /// The match's value is dropped: its arms are statement blocks.
    Discard,
    /// The match's value is read: its arms are value expressions.
    Value,
}

/// Where the blocks nested in an expression sit, when that expression is
/// reached in a **discarded** position — an expression statement, or the tail
/// of a block walked in statement position. Its own value is dropped there, so
/// the blocks it holds are statements too, and a store parked in one of their
/// tails is lifted.
///
/// One rule, two readers. The walk ([`Walker::reach_discarded_expr`]) lifts a
/// tail store out of exactly these blocks; the launch-handle store scan
/// (`handles::abandoned::HandleStoreScan`) counts a store in the same
/// positions. Read as a value there, a `match` arm would drop a handle the walk
/// lifts, and the exit cancel would reach a handle a store gave to another
/// owner.
#[derive(Clone, Copy, Debug)]
pub(in super::super) enum DiscardedShape {
    /// A block: its own body is a statement block.
    Block,
    /// A `match`: its scrutinee and guards are read, its arms are discarded.
    Match,
    /// A `match type` over a not-yet-folded type: its arms are discarded.
    MatchType,
    /// Anything else: read through, so the blocks it holds are values.
    ReadThrough,
}

impl DiscardedShape {
    /// The shape of `expr` when its value is discarded.
    pub(in super::super) fn of(expr: &HirExpr) -> Self {
        match &expr.kind {
            HirExprKind::Block(_) => Self::Block,
            HirExprKind::Match(_) => Self::Match,
            HirExprKind::MatchType(_) => Self::MatchType,
            _ => Self::ReadThrough,
        }
    }
}

impl Walker<'_> {
    /// Reach the blocks living in `stmt`'s own expressions, each walked in the
    /// position it holds.
    ///
    /// A block is a value only where something reads it. The arms of a `match`
    /// that is a statement by itself are not read, so their tail stores keep the
    /// statement-position lift that releases the value a string accumulator or a
    /// `Shared` store supersedes; walked as values they stay in the tail, where
    /// that release is owed to nobody and the superseded buffer leaks.
    pub(super) fn reach_blocks_of(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::Expression(expr) = &mut stmt.kind {
            self.reach_discarded_expr(expr);
            return;
        }
        self.reaching_value_blocks(|walker| {
            visitor::rewrite_value_blocks_in_stmt(walker, stmt);
        });
    }

    /// Reach the blocks of an expression whose value nobody reads: an
    /// expression statement, or the tail of a block walked in statement
    /// position. [`DiscardedShape`] names which expressions keep their blocks
    /// in that position; any other is read through and its blocks are values.
    pub(super) fn reach_discarded_expr(&mut self, expr: &mut HirExpr) {
        match DiscardedShape::of(expr) {
            DiscardedShape::Block => {
                if let HirExprKind::Block(block) = &mut expr.kind {
                    self.rewrite_block(block);
                }
            }
            DiscardedShape::Match => {
                if let HirExprKind::Match(discarded) = &mut expr.kind {
                    self.reach_discarded_match(discarded);
                }
            }
            DiscardedShape::MatchType => {
                if let HirExprKind::MatchType(discarded) = &mut expr.kind {
                    for arm in &mut discarded.arms {
                        self.reach_discarded_expr(&mut arm.body);
                    }
                }
            }
            DiscardedShape::ReadThrough => {
                self.reaching_value_blocks(|walker| visitor::rewrite_value_blocks(walker, expr));
            }
        }
    }

    /// Reach the blocks of a `for` update, walked after the loop's own frame
    /// has closed.
    ///
    /// The update is outside the loop's jump scope (`LoopParts`): a `break` or
    /// `continue` written there leaves the loop *around* the `for`, so the
    /// cleanup it owes is that outer loop's, which only the enclosing frame
    /// holds. Its value is discarded.
    pub(super) fn reach_update_blocks(&mut self, update: &mut Option<HirExpr>) {
        if let Some(update) = update {
            self.reach_discarded_expr(update);
        }
    }

    /// [`Self::reach_discarded_expr`] for a `match`: the scrutinee and the
    /// guards are read, and an arm that is a block is not.
    fn reach_discarded_match(&mut self, discarded: &mut HirMatch) {
        self.reaching_value_blocks(|walker| {
            visitor::rewrite_value_blocks(walker, &mut discarded.scrutinee);
        });
        for arm in &mut discarded.arms {
            visitor::rewrite_pattern_value_blocks(self, &mut arm.pattern);
            if let Some(guard) = arm.guard.as_mut() {
                self.reaching_value_blocks(|walker| visitor::rewrite_value_blocks(walker, guard));
            }
            let span = arm.span;
            self.rewrite_arm_body(&mut arm.body, &arm.pattern, span, ArmPosition::Discard);
        }
    }

    /// Rewrite one arm body in the position its match holds it, with the arm's
    /// stamped payload binders in scope.
    ///
    /// A binder release is owed at the arm's end, and `rewrite_block` files it
    /// in the frame it pushes. An arm body that is not a block gets one, so the
    /// release has a scope to run at and the block's tail machinery can hoist
    /// the value past it when the body reads the binder.
    pub(super) fn rewrite_arm_body(
        &mut self,
        body: &mut HirExpr,
        pattern: &HirPattern,
        span: Span,
        position: ArmPosition,
    ) {
        let binders = self.arm_binder_cleanups(pattern);
        if binders.is_empty() {
            self.walk_arm_body(body, position);
            return;
        }
        self.wrap_arm_body_in_block(body, span);
        self.pending_binders = binders;
        self.walk_arm_body(body, position);
        self.pending_binders.clear();
    }

    fn walk_arm_body(&mut self, body: &mut HirExpr, position: ArmPosition) {
        match position {
            ArmPosition::Discard => self.reach_discarded_expr(body),
            ArmPosition::Value => {
                self.reaching_value_blocks(|walker| visitor::rewrite_value_blocks(walker, body));
            }
        }
    }

    /// The arm's binders a stamped partial move gave the payload to. Empty for
    /// a pattern that binds no covered payload, and for every read-only binder,
    /// whose release stays the scrutinee's.
    fn arm_binder_cleanups(&self, pattern: &HirPattern) -> Vec<LocalId> {
        let HirPattern::EnumVariant { bindings, .. } = pattern else {
            return Vec::new();
        };
        bindings
            .iter()
            .map(|(_, local)| *local)
            .filter(|local| self.binder_owns_payload.contains(local))
            .collect()
    }

    fn wrap_arm_body_in_block(&mut self, body: &mut HirExpr, span: Span) {
        if matches!(body.kind, HirExprKind::Block(_)) {
            return;
        }
        let ty = body.ty.clone();
        let placeholder = self.build_expr(span, ty.clone(), HirExprKind::Error);
        let inner = mem::replace(body, placeholder);
        let block = HirBlock {
            stmts: Vec::new(),
            result: Some(Box::new(inner)),
            span,
        };
        *body = self.build_expr(span, ty, HirExprKind::Block(Box::new(block)));
    }

    /// Stamp the throwing call(s) in a block's tail-expression
    /// (`block.result`) with the unwind cleanups active *now*. The caller
    /// times the invocation against the scope stack: with this block's
    /// frame still pushed when the result is evaluated before its decs
    /// (hoist), or after the pop when the fall-through decs already
    /// released the frame — so the snapshot never re-frees a local the
    /// fall-through path already dropped.
    pub(super) fn stamp_tail_throw(&mut self, block: &HirBlock) {
        if let Some(result) = &block.result {
            let result = result.clone();
            self.stamp_throwing_calls(&result, block.span);
        }
    }

    /// Pop this block's frame and emit what its fall-through exit owes —
    /// nothing after a diverging last statement, which already flushed it.
    pub(super) fn finalize_block_tail(
        &mut self,
        block: &mut HirBlock,
        rewritten: &mut Vec<HirStmt>,
    ) {
        if rewritten.last().is_some_and(terminates::stmt_exits) {
            self.pop_block_frame();
            return;
        }
        // The release of a displaced local value follows the store that parks in
        // the result, so the store must run ahead of the frame's exit entries.
        let after_store = mem::take(&mut self.store_epilogue);
        if self.tail_must_run_first(block) || !after_store.is_empty() {
            self.stamp_tail_throw(block);
            let entries = self.pop_block_frame();
            self.hoist_result_past_decs(block, entries, after_store, rewritten);
        } else {
            let entries = self.pop_block_frame();
            self.stamp_tail_throw(block);
            self.push_entries(rewritten, entries, block.span);
        }
    }

    /// Whether the block's value must run before its frame's exit entries:
    /// a `defer` may reach anything; a `Unit` value costs no temp and may read
    /// a raw address into a freed buffer; any value may read a released
    /// binding, directly or through a borrow alias of its owner (the read set
    /// is closed as `reads_freeable_owning_binding` closes it for a `return`).
    fn tail_must_run_first(&self, block: &HirBlock) -> bool {
        let (Some(result), Some(frame)) = (&block.result, self.exits.innermost_entries()) else {
            return false;
        };
        let read = self.held_with(self.reads_through(result));
        let reads_something = !read.is_empty();
        let released: Vec<LocalId> = frame
            .iter()
            .filter_map(CleanupEntry::released_local)
            .collect();
        let defers_something = frame.iter().any(CleanupEntry::is_deferred_body);

        defers_something
            || (result.ty == HirType::Unit && !frame.is_empty())
            || released.iter().any(|id| read.contains(id))
            || (!released.is_empty() && reads_something && result.ty.is_value_primitive())
    }

    /// Pop the frame this block pushed.
    fn pop_block_frame(&mut self) -> Vec<CleanupEntry> {
        match self.exits.close() {
            Ok(entries) => entries,
            Err(_) => {
                self.report_drift();
                Vec::new()
            }
        }
    }

    /// Emit `entries` in exit order, up to the first that leaves the block.
    fn push_entries(&mut self, out: &mut Vec<HirStmt>, entries: Vec<CleanupEntry>, span: Span) {
        let ordered: Vec<CleanupEntry> = entries.into_iter().rev().collect();
        for entry in self.batch(ordered, ExitEdge::Normal) {
            if self.push_entry(out, entry, span) {
                break;
            }
        }
    }

    /// Compute the block's value ahead of `entries`, then emit them.
    fn hoist_result_past_decs(
        &mut self,
        block: &mut HirBlock,
        entries: Vec<CleanupEntry>,
        after_store: Vec<HirStmt>,
        rewritten: &mut Vec<HirStmt>,
    ) {
        let Some(result) = block.result.take() else {
            return;
        };
        if result.ty == HirType::Unit {
            let span = result.span;
            rewritten.push(HirStmt::new(HirStmtKind::Expression(*result), span));
            rewritten.extend(after_store);
            self.push_entries(rewritten, entries, block.span);
        } else {
            self.hoist_value_into_temp(block, *result, entries, after_store, rewritten);
        }
    }

    /// Bind the value into a temp, release what it does not keep, yield the
    /// temp. Mirror of the `Return` hoist in `walk::stmt`.
    fn hoist_value_into_temp(
        &mut self,
        block: &mut HirBlock,
        result: HirExpr,
        entries: Vec<CleanupEntry>,
        after_store: Vec<HirStmt>,
        rewritten: &mut Vec<HirStmt>,
    ) {
        let ty = result.ty.clone();
        let kept = self.kept_alive_by(&result);
        let (tmp, decl) = self.hoist_into_temp(result, block.span);
        rewritten.push(decl);
        rewritten.extend(after_store);
        let released = entries
            .into_iter()
            .filter(|e| {
                !e.released_local()
                    .is_some_and(|local| kept.contains(&local))
            })
            .collect();
        self.push_entries(rewritten, released, block.span);
        block.result = Some(Box::new(self.build_expr(
            block.span,
            ty,
            HirExprKind::Local(tmp),
        )));
    }

    /// The bindings whose ownership moves into the hoisted temp: none for a
    /// scalar copy; otherwise what it escapes through, every adopted `own`
    /// parameter (no `LocalId` test sees those reads), and their owners.
    ///
    /// A string accumulator is kept only when it *is* the value: every other
    /// read of one copies its bytes (`reclaim::string_reclaim`), so a value
    /// computed from it names none of its storage.
    fn kept_alive_by(&self, result: &HirExpr) -> HashSet<LocalId> {
        if result.ty.is_value_primitive() {
            return HashSet::new();
        }
        let mut kept = self.kept_at_exit(result);
        let yielded = match &result.kind {
            HirExprKind::Local(local) => Some(*local),
            _ => None,
        };
        kept.retain(|local| Some(*local) == yielded || !self.string_accumulators.contains(*local));
        kept
    }
}
