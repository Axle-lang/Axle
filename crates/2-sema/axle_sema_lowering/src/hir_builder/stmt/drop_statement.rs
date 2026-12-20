//! `drop expr;` — the pointer-like requirement on the operand is checked here
//! rather than left to codegen, so a mismatch is a user-facing E0001 at the
//! operand's span instead of an internal codegen trace.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::expression::Expression as AstExpression;
use axle_hir::stmt::{HirStmt, HirStmtKind};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;

pub(crate) fn lower(ctx: &mut LowerCtx, value: &AstExpression, span: Span) -> HirStmt {
    let v = expr::convert_expression(ctx, value);
    // `Error` is the post-diagnostic placeholder upstream; re-reporting it
    // would stack a second message on one mistake.
    if matches!(v.ty, HirType::Nullable(_)) {
        let found = ctx.pretty_type(&v.ty);
        ctx.err(SemanticError::drop_of_nullable(&found, v.span));
    } else if !matches!(v.ty, HirType::Error) && !v.ty.is_freeable() {
        let found = ctx.pretty_type(&v.ty);
        // Anchored on the operand, not the whole `drop expr;`, so ariadne
        // underlines the offending expression — `throw`'s convention.
        ctx.err(SemanticError::drop_not_pointer(&found, v.span));
    }
    if v.is_projected_out_of_refcounted() {
        ctx.err(SemanticError::drop_of_refcounted_projection(v.span));
    }
    HirStmt::new(HirStmtKind::Free(v), span)
}

#[cfg(test)]
mod tests {
    use axle_common::NodeId;

    use axle_ast::expression::{Expression, ExpressionKind};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn drop_wraps_expression() {
        let mut ctx = LowerCtx::new();
        let v = Expression::new(ExpressionKind::IntLiteral(7), sp(), NodeId::new(0));
        let s = lower(&mut ctx, &v, sp());
        assert!(matches!(s.kind, HirStmtKind::Free(_)));
    }

    #[test]
    fn drop_non_pointer_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let v = Expression::new(ExpressionKind::IntLiteral(7), sp(), NodeId::new(0));
        let _ = lower(&mut ctx, &v, sp());
        assert!(
            !ctx.errors.is_empty(),
            "drop of a non-pointer operand must emit a diagnostic"
        );
        assert!(
            ctx.errors
                .iter()
                .any(|e| e.message.contains("owned object")),
            "the diagnostic must mention the pointer-like requirement, got {:?}",
            ctx.errors
        );
    }
}
