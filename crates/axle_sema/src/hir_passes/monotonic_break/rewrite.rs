//! HIR mutation step of the monotonic-flag → `break` rewrite.
//!
//! Takes a for-loop body that pattern detection has approved and
//! transforms it from `[If(!flag, then, None, None)]` into
//! `[If(flag, [Break], None, None), …then.stmts]`. New `HirNodeId`s
//! are minted via the parent `Rewriter`'s id counter.

use axle_diagnostics::{Span, SyntheticReason};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirIfStmt, HirNodeId, HirStmt, HirStmtKind, HirType, LocalId,
};

use super::Rewriter;

/// Replace `body = [If(!flag, then, None, None)]` with
/// `body = [If(flag, [Break], None, None), …then.stmts]`.
pub(super) fn rewrite_body_with_break(body: &mut HirBlock, flag: LocalId, rw: &mut Rewriter<'_>) {
    // `body.stmts` has exactly one If stmt. Take it and decompose.
    let if_stmt = body.stmts.remove(0);
    let HirStmtKind::If(if_payload) = if_stmt.kind else {
        // `detect_monotonic_flag_pattern` filtered for `If`; this
        // branch is unreachable. Restore the stmt and bail to be
        // defensive — surfaces no regression in pathological HIR.
        body.stmts
            .insert(0, HirStmt::new(if_stmt.kind, if_stmt.span));
        return;
    };
    let span = if_stmt.span;

    let break_check = build_break_check(flag, span, rw);
    let then_block = if_payload.then_block;

    let mut new_stmts = Vec::with_capacity(1 + then_block.stmts.len());
    new_stmts.push(break_check);
    new_stmts.extend(then_block.stmts);
    body.stmts = new_stmts;
    body.result = then_block.result;
}

/// Build `if (Local(flag)) { break; }` as a fresh `HirStmt`. The span
/// is marked `Inherited{StrengthReduce}` so downstream diagnostics can
/// trace the synthetic origin.
fn build_break_check(flag: LocalId, src_span: Span, rw: &mut Rewriter<'_>) -> HirStmt {
    let span = Span::Inherited {
        from: src_span.primary(),
        reason: SyntheticReason::StrengthReduce,
    };
    let cond = HirExpr::new(rw.mint(), span, HirType::Bool, HirExprKind::Local(flag));
    let break_stmt = HirStmt::new(HirStmtKind::Break, span);
    let then_block = HirBlock::new(vec![break_stmt], span);
    let if_payload = HirIfStmt {
        condition: cond,
        then_block,
        else_block: None,
        else_if: None,
    };
    HirStmt::new(HirStmtKind::If(if_payload), span)
}

/// Convenience for the `Rewriter::mint` site — kept private to this
/// module so the rewriter trait impl in `mod.rs` doesn't need to
/// expose its private helper.
impl<'a> Rewriter<'a> {
    pub(super) fn mint(&mut self) -> HirNodeId {
        let id = HirNodeId::new(*self.next_id);
        *self.next_id += 1;
        id
    }
}
