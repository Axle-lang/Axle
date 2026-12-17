//! The pass's HIR descent: where a loop is found, decided and installed, plus
//! the id-allocator plumbing the rewrite mints through.
//!
//! Entry: one function's mutable body, walked by `run`. Exit: every candidate
//! loop either replaced by its vector form or left scalar, and one decision
//! filed per candidate under `Subject::Vectorisation`.
//!
//! Descent is `walk_hir_block_mut`, bottom-up, so a new statement kind cannot
//! hide a loop from the pass. A loop is attempted with the statements before
//! it, which seed a counted `while`. The rewrite is installed — and re-stamped — at
//! its single installation point: it clones the loop it replaces and reuses
//! the bound and body across the main range, the tail range and both loops, so
//! every reuse would otherwise carry one `HirNodeId` on several nodes.

use axle_hir_core::stamp::Reason;

use axle_hir::build::NodeBuilder;
use axle_hir::program::NodeIdAllocator;
use axle_hir::stmt::{HirBlock, HirStmtKind};
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};

use axle_sema_decisions::{record, Decision, Outcome, Subject};
use axle_sema_kernel::pass::Changed;

use crate::hir_passes::loops::auto_vectorize::account::Detail;
use crate::hir_passes::loops::auto_vectorize::refusal::Standing;
use crate::hir_passes::loops::auto_vectorize::Vectorizer;

impl NodeBuilder for Vectorizer<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirVisitMut for Vectorizer<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        walk_hir_block_mut(self, block);

        for i in 0..block.stmts.len() {
            // Only a loop is a candidate; anything else is not a refusal, and
            // neither is a `while` that is no counted one.
            let attempt = self.try_vectorize_at(&block.stmts, i);
            let candidate = matches!(
                block.stmts[i].kind,
                HirStmtKind::ForOf(_) | HirStmtKind::ForLoop(_) | HirStmtKind::While(_)
            ) && !matches!(&attempt, Err(refusal) if refusal.standing == Standing::NotACandidate);

            if candidate {
                // The journal needs both the premise and the term this loop
                // missed; only `analyze` saw the loop's own shape.
                let (outcome, detail) = match &attempt {
                    Ok(rewrite) => (
                        Outcome::Applied(Reason::LoopInvariantVerified),
                        Detail::Rewritten(rewrite.account),
                    ),
                    Err(refusal) => (
                        Outcome::Declined(refusal.blocker),
                        Detail::Refused(refusal.detail),
                    ),
                };

                let site = block.stmts[i].kind.as_loop().and_then(|l| l.anchor());
                let function = self.function;
                record(move || Decision {
                    pass: "auto_vectorize",
                    function: Some(function),
                    node: site,
                    subject: Subject::Vectorisation,
                    outcome,
                    detail: detail.words(),
                });
            }

            if let Ok(rewrite) = attempt {
                let mut rewritten = rewrite.stmt;
                axle_hir::build::refresh_stmt_ids(&mut rewritten, self.ids);
                block.stmts[i] = rewritten;
                self.rewrote = Changed::Yes;
            }
        }
    }
}
