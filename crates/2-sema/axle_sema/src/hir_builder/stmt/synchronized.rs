//! `synchronized (lock) { … }` — the lock operand (when written) and the body
//! are lowered independently; whether a lock is present is the HIR's
//! `Option`, so codegen branches on the node rather than on a flag.

use axle_ast::statement::Block as AstBlock;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirStmt, HirStmtKind, HirSynchronizedStmt};

use super::block;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;

pub(crate) fn synchronized(
    ctx: &mut LowerCtx,
    lock: Option<&AstExpression>,
    body: &AstBlock,
    span: Span,
) -> HirStmt {
    let lock_hir = lock.map(|l| expr::convert_expression(ctx, l));
    let body_hir = block::convert(ctx, body);
    HirStmt::new(
        HirStmtKind::Synchronized(HirSynchronizedStmt {
            lock: lock_hir,
            body: body_hir,
        }),
        span,
    )
}

#[cfg(test)]
mod tests {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_common::NodeId;

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn synchronized_with_lock() {
        let mut ctx = LowerCtx::new();
        let lock = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let s = synchronized(&mut ctx, Some(&lock), &AstBlock::empty(sp()), sp());
        let HirStmtKind::Synchronized(HirSynchronizedStmt { lock, .. }) = s.kind else {
            panic!();
        };
        assert!(lock.is_some());
    }
}
