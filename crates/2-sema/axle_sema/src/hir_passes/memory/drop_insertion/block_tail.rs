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

use std::collections::HashSet;

use axle_hir::{HirBlock, HirExprKind, HirStmt, HirStmtKind, HirType, NodeBuilder};

use super::{
    collectors::{collect_exit_escaping_locals, collect_locals},
    terminates, CleanupEntry, ScopeSerial, Walker,
};
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::CleanupScope;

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

    /// Finalize a block after its statements are rewritten: stamp the
    /// tail-expression's throwing calls, pop this scope frame, then emit
    /// its fall-through decs (or hoist the result past them). Splits the
    /// scope-exit mechanics out of [`super::Walker::rewrite_block`].
    pub(super) fn finalize_block_tail(
        &mut self,
        block: &mut HirBlock,
        rewritten: &mut Vec<HirStmt>,
    ) {
        // A trailing statement that diverges on every path means control
        // never reaches the fall-through — its inner `return` already
        // flushed the decs, so appending decs here would be unreachable IR
        // (and a spurious missing-return). See [`super::terminates::stmt_exits`].
        let ends_on_terminator = rewritten.last().is_some_and(terminates::stmt_exits);

        // `hoist`: the tail result reads a binding this frame drops, so it is
        // bound into a temp first. A returnable-POD tail reading any local is
        // hoisted too — the local may borrow-alias owned storage, and a scalar
        // copy bound first cannot dangle.
        //
        // A pending `defer` forces the hoist whatever the result reads: its body
        // runs after the block's value, so leaving the result in place would run
        // it first.
        //
        // A `Unit` tail forces it whenever the frame owes anything: it binds no
        // temp, yet may read through a raw address into a buffer the exit frees,
        // which no per-binding test sees.
        let hoist = !ends_on_terminator
            && block.result.as_ref().is_some_and(|r| {
                let read = collect_locals(r);
                let reads_something = !read.is_empty() || self.exit_may_read_adopted();
                self.scopes.last().is_some_and(|s| {
                    s.entries
                        .iter()
                        .any(|e| matches!(e, CleanupEntry::Defer(_)))
                        || (r.ty == HirType::Unit && !s.entries.is_empty())
                        || s.releases().any(|id| read.contains(&id))
                        || (s.releases().next().is_some()
                            && reads_something
                            && r.ty.is_value_primitive())
                })
            });

        // Stamp the tail-expression's throwing call so its owned-local cleanups
        // run on the unwind edge. With `hoist` the frame is still live, so
        // stamp before the pop; otherwise the fall-through decs already
        // released it — stamp after, the enclosing scopes only, or a restamp
        // double-frees.
        if hoist {
            self.stamp_tail_throw(block);
        }
        let scope = match self.scopes.pop() {
            Some(s) => s,
            None => {
                self.errors
                    .push(SemanticError::drop_insertion_scope_imbalance(self.fn_span));
                CleanupScope {
                    serial: ScopeSerial(u32::MAX),
                    entries: Vec::new(),
                }
            }
        };
        if !ends_on_terminator && !hoist {
            self.stamp_tail_throw(block);
        }
        if ends_on_terminator {
            return;
        }
        // The result is evaluated after these statements, so a drop here would
        // free a binding the result still reads (UAF); `hoist` binds the result
        // into a temp first. A `defer` runs at its own block's exit — carrying
        // it to the function exit would schedule it after its frame's releases.
        // `batch` reads this exit's release order into `ruled_out` before any
        // entry is emitted, so each decrement knows whether a later release of
        // the same object follows it in this batch.
        let entries = self.batch(scope.entries);
        if hoist {
            self.hoist_result_past_decs(block, entries, rewritten);
        } else {
            for entry in entries.into_iter().rev() {
                if self.push_entry(rewritten, entry, block.span) {
                    break;
                }
            }
        }
    }

    /// Bind the block result into a temp, emit this frame's fall-through
    /// decs, and replace the result with a read of the temp. A self-contained
    /// scalar result (`is_returnable_pod`, e.g. a tail `s.n`) is a copy that
    /// cannot alias the freed storage, so every owning binding is released;
    /// any other result may alias an owning binding, so the bindings it
    /// escapes through are kept alive (ownership transfers into the temp).
    /// Mirror of the `Return` hoist in [`super::handle_stmt`].
    fn hoist_result_past_decs(
        &mut self,
        block: &mut HirBlock,
        entries: Vec<CleanupEntry>,
        rewritten: &mut Vec<HirStmt>,
    ) {
        let Some(result) = block.result.take() else {
            return;
        };
        let ty = result.ty.clone();
        // A `Unit` tail carries no value to yield, so there is nothing to
        // bind: demoting it to a statement puts it ahead of the entries
        // with no temp at all. Minting one would declare a local of a type
        // that holds nothing and hand codegen a read of it.
        if ty == HirType::Unit {
            let span = result.span;
            rewritten.push(HirStmt::new(HirStmtKind::Expression(*result), span));
            for entry in entries.into_iter().rev() {
                if self.push_entry(rewritten, entry, block.span) {
                    break;
                }
            }
            return;
        }
        let mut skip = if ty.is_value_primitive() {
            HashSet::new()
        } else {
            collect_exit_escaping_locals(&result, self.facts, self.strings)
        };
        // A non-scalar result may read through an adopted `own` parameter, and
        // no `LocalId`-keyed test can see that (`exit_may_read_adopted`). Keep
        // those bindings: skipping one would restore the leak the binding
        // prevents.
        if !ty.is_value_primitive() && self.exit_may_read_adopted() {
            skip.extend(self.adopted_params.iter().copied());
        }
        // A local in the skip set may only *name* storage another local owns,
        // which owes that owner the same reprieve a `return` gives it.
        self.borrow_aliases.expand(&mut skip);
        let (tmp, decl) = self.hoist_into_temp(*result, block.span);
        rewritten.push(decl);
        for entry in entries.into_iter().rev() {
            if let CleanupEntry::Release(local) = &entry {
                if skip.contains(local) {
                    continue;
                }
            }
            if self.push_entry(rewritten, entry, block.span) {
                break;
            }
        }
        block.result = Some(Box::new(self.build_expr(
            block.span,
            ty,
            HirExprKind::Local(tmp),
        )));
    }
}
