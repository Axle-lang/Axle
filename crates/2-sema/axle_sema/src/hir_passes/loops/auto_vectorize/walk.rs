//! The pass's HIR descent: where a loop is found, decided and installed, plus
//! the id-allocator plumbing the rewrite mints through.
//!
//! Entry: one function's mutable body, walked by `run`. Exit: every candidate
//! loop either replaced by its vector form or left scalar, and one decision
//! filed per candidate under `Subject::Vectorisation`.
//!
//! Descent is `walk_hir_block_mut`, bottom-up, so a new statement kind cannot
//! hide a loop from the pass. The rewrite is installed — and re-stamped — at
//! its single installation point: it clones the loop it replaces and reuses
//! the bound and body across the main range, the tail range and both loops, so
//! every reuse would otherwise carry one `HirNodeId` on several nodes.

use axle_hir::decision::{record, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};
use axle_hir::{HirBlock, HirNodeId, HirStmt, HirStmtKind, NodeBuilder, NodeIdAllocator, Reason};

use crate::hir_passes::loops::auto_vectorize::Vectorizer;

/// The node a loop's decision is filed against.
///
/// A `HirStmt` carries no id, so the statement cannot be the site. The
/// iterable of a `for … of` and the test of a C-style `for` are the loop's own
/// expressions and identify it within its function.
fn loop_anchor(stmt: &HirStmt) -> Option<HirNodeId> {
    match &stmt.kind {
        HirStmtKind::ForOf(f) => Some(f.iterable.id),
        HirStmtKind::ForLoop(f) => f.condition.as_ref().map(|c| c.id),
        _ => None,
    }
}

impl NodeBuilder for Vectorizer<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirVisitMut for Vectorizer<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        // Bottom-up: vectorise inner loops before the enclosing block
        // inspects them. Descent is delegated to the central walker so
        // a new statement kind can't hide a loop from this pass.
        walk_hir_block_mut(self, block);
        for i in 0..block.stmts.len() {
            // Only a loop is a candidate; anything else is not a refusal.
            let candidate = matches!(
                block.stmts[i].kind,
                HirStmtKind::ForOf(_) | HirStmtKind::ForLoop(_)
            );
            let attempt = self.try_vectorize(&block.stmts[i]);
            if candidate {
                // The refusal carries both halves the line needs: the premise a
                // reader could supply, and the term that premise was missing at
                // *this* loop. Neither is recoverable here — `analyze` is the
                // only place that saw the loop's own shape.
                let (outcome, detail) = match &attempt {
                    Ok(_) => (
                        Outcome::Applied(Reason::LoopInvariantVerified),
                        "rewritten into a vector main loop with a scalar residual",
                    ),
                    Err(refusal) => (Outcome::Declined(refusal.blocker), refusal.detail),
                };
                // A `HirStmt` carries no id, so the loop's own iterable / test
                // is the node the decision is about.
                let site = loop_anchor(&block.stmts[i]);
                let function = self.function;
                record(move || Decision {
                    pass: "auto_vectorize",
                    function: Some(function),
                    node: site,
                    subject: Subject::Vectorisation,
                    outcome,
                    detail: detail.to_string(),
                });
            }
            if let Ok(mut rewritten) = attempt {
                // The rewrite clones the loop it replaces and reuses its parts —
                // the bound in the main range, the tail range and the aligned
                // trip count, the body in both loops — so every reuse would
                // carry one id on several nodes. One installation point, any
                // number of clone sites: the re-stamp belongs to the point.
                axle_hir::refresh_stmt_ids(&mut rewritten, self.ids);
                block.stmts[i] = rewritten;
            }
        }
    }
}
