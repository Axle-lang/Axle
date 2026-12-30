//! The fall-through exit of a block: what its frame releases when control
//! reaches the closing brace, and whether the block's value is computed before.
//!
//! ```text
//!  { let a = make(); a.size() }        the value reads `a`, so it runs first:
//!
//!  let a = make();
//!  let tmp = a.size();                 the value, bound ahead of the releases
//!  release a;                          what the frame owes
//!  tmp                                 what the block yields
//! ```
//!
//! A value that reads nothing the frame releases stays where it was written, and
//! runs after the releases.
//!
//! *Which* entries an exit runs is `walk::exit_chain`'s answer. The same order is
//! settled for a `return` in `walk::return_exit`.
//!
//! Entry: the block's statements are rewritten and its frame is still open.
//! Exit: the frame is closed, and every entry it owed is in the statements.

use std::collections::HashSet;
use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use super::exit_chain::ExitChain;
use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::ledger::scope::{CleanupEntry, ExitEdge};

impl Walker<'_> {
    /// Close the frame of `block`, whose statements are `out`, and write what falling
    /// out of it owes.
    ///
    /// A last statement that leaves has already run the frame's entries.
    pub(super) fn finalize_block_tail(&mut self, block: &mut HirBlock, out: &mut Vec<HirStmt>) {
        if out.last().is_some_and(HirStmt::leaves_join) {
            self.close_block_frame();
            return;
        }

        // The release of what a store in the tail displaced comes right after that
        // store, so the store cannot stay behind the frame's releases.
        let after_value = mem::take(&mut self.store_epilogue);

        block.result = match block.result.take() {
            Some(value) if !after_value.is_empty() || self.runs_before_releases(&value) => self
                .value_then_releases(*value, after_value, block.span, out)
                .map(Box::new),
            left_in_place => {
                out.extend(after_value);
                self.releases_then_value(left_in_place.as_deref(), block.span, out);
                left_in_place
            }
        };
    }

    /// Whether `value` has to run before the open frame's entries.
    ///
    /// | It has to when | Because |
    /// |---|---|
    /// | the frame runs a `defer` | the deferred body may write anything the value reads |
    /// | the value is `Unit` | it needs no temp, and may hold the raw address of a freed buffer |
    /// | it reads a name the frame releases | that name is gone afterwards |
    /// | it is a number read out of some name | the name may be a view of what is released |
    fn runs_before_releases(&self, value: &HirExpr) -> bool {
        let frame = self.exits.innermost_entries().unwrap_or_default();
        if frame.is_empty() {
            return false;
        }
        if value.ty == HirType::Unit || frame.iter().any(CleanupEntry::is_deferred_body) {
            return true;
        }

        let released: Vec<LocalId> = frame
            .iter()
            .filter_map(CleanupEntry::released_local)
            .collect();
        if released.is_empty() {
            return false;
        }
        let read = self.held_with(self.reads_through(value));
        let is_copied_out_of_a_name =
            !read.is_empty() && self.tables.exit_retention.leaves_as_plain_data(value);
        is_copied_out_of_a_name || released.iter().any(|name| read.contains(name))
    }

    /// Run `value`, then `after_value`, then the releases. The answer is what the
    /// block yields in its place.
    ///
    /// A call of `value` that raises finds the frame still full, and releases it.
    fn value_then_releases(
        &mut self,
        value: HirExpr,
        after_value: Vec<HirStmt>,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> Option<HirExpr> {
        self.stamp_throwing_calls(&value, span);

        if value.ty == HirType::Unit {
            let at = value.span;
            out.push(HirStmt::new(HirStmtKind::Expression(value), at));
            out.extend(after_value);
            self.release_block_frame(&HashSet::new(), span, out);
            return None;
        }

        let ty = value.ty.clone();
        let leaving = self.kept_alive_by(&value);
        self.note_counts_left(&value, &leaving);

        let (temp, declaration) = self.hoist_into_temp(value, span);
        out.push(declaration);
        out.extend(after_value);
        self.release_block_frame(&leaving, span, out);
        Some(self.build_expr(span, ty, HirExprKind::Local(temp)))
    }

    /// Run the releases, and leave `value` to run after them.
    ///
    /// A call of `value` that raises finds the frame closed, and releases nothing of
    /// it a second time.
    fn releases_then_value(&mut self, value: Option<&HirExpr>, span: Span, out: &mut Vec<HirStmt>) {
        self.release_block_frame(&HashSet::new(), span, out);
        if let Some(value) = value {
            self.stamp_throwing_calls(value, span);
        }
    }

    /// Write what the innermost frame owes, but for the names of `spared`, and close it.
    fn release_block_frame(
        &mut self,
        spared: &HashSet<LocalId>,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        let chain = ExitChain::sparing(self.exits.leaving_block(), spared, ExitEdge::Normal);
        self.fall_out(chain, span, out);
        self.close_block_frame();
    }

    fn close_block_frame(&mut self) {
        if self.exits.close().is_err() {
            self.report_drift();
        }
    }

    /// The names whose storage leaves with `value`: none for plain data, which is
    /// copied.
    ///
    /// A string accumulator stays only when it *is* the value. Every other read of one
    /// copies its bytes (`reclaim::string_reclaim`), and names none of its storage.
    fn kept_alive_by(&self, value: &HirExpr) -> HashSet<LocalId> {
        if self.tables.exit_retention.leaves_as_plain_data(value) {
            return HashSet::new();
        }
        let yielded = value.reads_local();
        let mut kept = self.kept_at_exit(value);
        kept.retain(|name| Some(*name) == yielded || !self.string_accumulators.contains(*name));
        kept
    }
}
