//! Assembly of the machine's entry chain: the segmented arms become
//! `while (true) { if (__state == 0) {arm 0} else if (__state == 1) … }`.
//!
//! Entry: the arms [`Segmenter`] filled, index-paired with the predecessor
//! graph it wired. Exit: one `if` chain routing on `frame.__state`, or — for a
//! stream whose arms all came out empty, which no well-formed machine produces
//! — the same neutral `return;` the innermost arm ends on.
//!
//! The chain's shape is what makes the arms loops: an arm that sets `__state`
//! and falls out of the chain is re-dispatched by the `while (true)` header,
//! which is why the innermost arm terminates rather than falling through.

use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::naming::MACHINE_STATE_FIELD_INDEX;
use axle_hir_core::ops::CmpOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirCmpBinary, HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind};

use crate::error::SemanticError;
use crate::hir_passes::concurrency::machine_lowering::extract::return_none;

use super::{Segmenter, PASS_NAME};

impl Segmenter<'_> {
    /// Assemble `if (__state == 0) {arm0} else if (__state == 1) …`.
    pub(super) fn into_dispatch(mut self) -> HirStmt {
        let span = self.span;
        let mut chain: Option<HirStmt> = None;
        for k in (0..self.arms.len()).rev() {
            let body = mem::take(&mut self.arms[k]);
            if body.is_empty() {
                // Only scratch arms (drained into an inline block) are
                // legitimately empty; a transition target is always filled.
                // Every empty arm is checked, including the highest-index one
                // the reversed walk visits first — gating behind
                // `chain.is_some()` would leave that arm's drop undetected.
                if !self.graph.preds()[k].is_empty() {
                    self.errors.push(SemanticError::lowering_invariant_broken(
                        PASS_NAME,
                        "a state-transition target arm was left empty",
                        span,
                    ));
                }
                if chain.is_some() {
                    continue;
                }
            }
            let cond = self.state_eq(k as i128, span);
            let else_arm = match chain.take() {
                Some(s) => Some(HirElse::ElseIf(Box::new(s))),
                // Innermost arm: `__state` is always one of the enumerated
                // indices, so terminate with a neutral `return` rather than
                // fall through to the `while(true)` header — a dead back-edge
                // LLVM could not otherwise prove terminates.
                None => Some(HirElse::Block(HirBlock::new(vec![return_none(span)], span))),
            };
            let if_stmt = HirStmt::new(
                HirStmtKind::If(HirIfStmt {
                    condition: cond,
                    then_block: HirBlock::new(body, span),
                    else_arm,
                }),
                span,
            );
            chain = Some(if_stmt);
        }
        // The last arm always carries the seeded DONE-store + `Return`, so
        // the fallback is unreachable on a well-formed machine — a neutral
        // `return;` guard-rail, not a panic, if a refactor empties every arm.
        chain.unwrap_or_else(|| return_none(span))
    }

    /// `frame.__state == k`
    fn state_eq(&mut self, k: i128, span: Span) -> HirExpr {
        let state = self
            .rewriter()
            .field_read(MACHINE_STATE_FIELD_INDEX, HirType::I64, span);
        let lit = self.build_expr(span, HirType::I64, HirExprKind::IntLiteral(k));
        self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op: CmpOp::Eq,
                lhs: Box::new(state),
                rhs: Box::new(lit),
                unified_ty: HirType::I64,
            }),
        )
    }
}
