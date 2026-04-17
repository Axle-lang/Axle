//! AST unary expression → HIR `Unary`.
//!
//! Audit §5.1 — `Unary { op, operand }` dispatches here. The
//! operand is converted first (recurses through the dispatcher),
//! then the AST's `UnaryOp` is translated to its HIR counterpart.
//!
//! Type rule (MVP): the HIR unary expression carries the operand's
//! type as its own. Sema's operator compatibility check — e.g.
//! rejecting `!42` (LogicalNot on integer) — lands in a later
//! commit when diagnostics are wired.

use super::super::ctx::SemaCtx;
use axle_ast::expression::UnaryOp as AstUnaryOp;
use axle_ast::Expression as AstExpression;
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, UnaryOp};

pub fn check(
    ctx: &mut SemaCtx,
    op: &AstUnaryOp,
    operand: &AstExpression,
    span: Span,
) -> HirExpr {
    let hir_operand = super::convert_expression(ctx, operand);
    let hir_op = translate_op(op);
    let ty = hir_operand.ty.clone();
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::Unary {
            op: hir_op,
            operand: Box::new(hir_operand),
        },
    )
}

fn translate_op(op: &AstUnaryOp) -> UnaryOp {
    match op {
        AstUnaryOp::Negate => UnaryOp::Neg,
        AstUnaryOp::LogicalNot => UnaryOp::LogicalNot,
        AstUnaryOp::BitNot => UnaryOp::BitNot,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId};
    use axle_hir::HirType;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn negate_int_preserves_i32() {
        let mut ctx = SemaCtx::new();
        let operand = Expression::new(ExpressionKind::IntLiteral(5), sp(), NodeId::new(0));
        let hir = check(&mut ctx, &AstUnaryOp::Negate, &operand, sp());
        assert_eq!(hir.ty, HirType::I32);
        match hir.kind {
            HirExprKind::Unary {
                op: UnaryOp::Neg,
                operand,
            } => assert!(matches!(operand.kind, HirExprKind::IntLiteral(5))),
            other => panic!("unexpected: {:?}", other),
        }
    }

    #[test]
    fn logical_not_preserves_bool() {
        let mut ctx = SemaCtx::new();
        let operand = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let hir = check(&mut ctx, &AstUnaryOp::LogicalNot, &operand, sp());
        assert_eq!(hir.ty, HirType::Bool);
        assert!(matches!(
            hir.kind,
            HirExprKind::Unary {
                op: UnaryOp::LogicalNot,
                ..
            }
        ));
    }

    #[test]
    fn bit_not_preserves_operand_type() {
        let mut ctx = SemaCtx::new();
        let operand = Expression::new(ExpressionKind::IntLiteral(0xff), sp(), NodeId::new(0));
        let hir = check(&mut ctx, &AstUnaryOp::BitNot, &operand, sp());
        assert_eq!(hir.ty, HirType::I32);
        assert!(matches!(
            hir.kind,
            HirExprKind::Unary {
                op: UnaryOp::BitNot,
                ..
            }
        ));
    }
}
