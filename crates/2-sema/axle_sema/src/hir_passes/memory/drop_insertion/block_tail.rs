//! The fall-through exit of a block: what its frame owes when control
//! reaches the closing brace, and where the block's value is computed
//! relative to that.
//!
//! Split from [`super::walker_ops`] because the question here is a
//! different one: `walker_ops` answers *which* entries an exit emits,
//! this module answers *when* the tail value is bound so those entries
//! can run after it. Entry invariant: the block's statements are already
//! rewritten and this block's frame is still pushed. Exit: the frame is
//! popped and every entry it owed is in `rewritten`.
//!
//! A `block.result` runs after the block's statements, hence after any entry
//! appended to them; when an entry could free what it reads, it is hoisted.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirStmt, HirStmtKind, HirType, LocalId, NodeBuilder,
};

use super::{
    collectors::{collect_exit_escaping_locals, collect_locals},
    terminates, CleanupEntry, CleanupScope, ScopeSerial, Walker,
};
use crate::error::SemanticError;

impl Walker<'_> {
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
        if self.tail_must_run_first(block) {
            self.stamp_tail_throw(block);
            let entries = self.pop_block_frame();
            self.hoist_result_past_decs(block, entries, rewritten);
        } else {
            let entries = self.pop_block_frame();
            self.stamp_tail_throw(block);
            self.push_entries(rewritten, entries, block.span);
        }
    }

    /// Whether the block's value must run before its frame's exit entries:
    /// a `defer` may reach anything; a `Unit` value costs no temp and may read
    /// a raw address into a freed buffer; any value may read a released
    /// binding; a scalar may read one through a borrow alias.
    fn tail_must_run_first(&self, block: &HirBlock) -> bool {
        let (Some(result), Some(frame)) = (&block.result, self.scopes.last()) else {
            return false;
        };
        let read = collect_locals(result);
        let reads_something = !read.is_empty() || self.exit_may_read_adopted();
        let releases_something = frame.releases().next().is_some();

        frame
            .entries
            .iter()
            .any(|e| matches!(e, CleanupEntry::Defer(_)))
            || (result.ty == HirType::Unit && !frame.entries.is_empty())
            || frame.releases().any(|id| read.contains(&id))
            || (releases_something && reads_something && result.ty.is_value_primitive())
    }

    /// Pop the frame this block pushed.
    fn pop_block_frame(&mut self) -> Vec<CleanupEntry> {
        let scope = self.scopes.pop().unwrap_or_else(|| {
            self.errors
                .push(SemanticError::drop_insertion_scope_imbalance(self.fn_span));
            CleanupScope {
                serial: ScopeSerial(u32::MAX),
                entries: Vec::new(),
            }
        });
        scope.entries
    }

    /// Emit `entries` in exit order, up to the first that leaves the block.
    fn push_entries(&mut self, out: &mut Vec<HirStmt>, entries: Vec<CleanupEntry>, span: Span) {
        let ordered: Vec<CleanupEntry> = entries.into_iter().rev().collect();
        for entry in self.batch(ordered) {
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
        rewritten: &mut Vec<HirStmt>,
    ) {
        let Some(result) = block.result.take() else {
            return;
        };
        if result.ty == HirType::Unit {
            let span = result.span;
            rewritten.push(HirStmt::new(HirStmtKind::Expression(*result), span));
            self.push_entries(rewritten, entries, block.span);
        } else {
            self.hoist_value_into_temp(block, *result, entries, rewritten);
        }
    }

    /// Bind the value into a temp, release what it does not keep, yield the
    /// temp. Mirror of the `Return` hoist in [`super::handle_stmt`].
    fn hoist_value_into_temp(
        &mut self,
        block: &mut HirBlock,
        result: HirExpr,
        entries: Vec<CleanupEntry>,
        rewritten: &mut Vec<HirStmt>,
    ) {
        let ty = result.ty.clone();
        let kept = self.kept_alive_by(&result);
        let (tmp, decl) = self.hoist_into_temp(result, block.span);
        rewritten.push(decl);
        let released = entries
            .into_iter()
            .filter(|e| !matches!(e, CleanupEntry::Release(local) if kept.contains(local)))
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
    /// read of one copies its bytes ([`super::string_reclaim`]), so a value
    /// computed from it names none of its storage.
    fn kept_alive_by(&self, result: &HirExpr) -> HashSet<LocalId> {
        if result.ty.is_value_primitive() {
            return HashSet::new();
        }
        let mut kept = collect_exit_escaping_locals(result, self.facts, self.strings);
        if self.exit_may_read_adopted() {
            kept.extend(self.adopted_params.iter().copied());
        }
        self.borrow_aliases.expand(&mut kept);
        let yielded = match &result.kind {
            HirExprKind::Local(local) => Some(*local),
            _ => None,
        };
        kept.retain(|local| Some(*local) == yielded || !self.string_accumulators.contains(*local));
        kept
    }
}
