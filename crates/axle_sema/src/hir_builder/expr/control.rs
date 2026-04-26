//! Control-flow-as-expression: `{ block }`, `cond ? a : b`,
//! `async { block }`.
//!
//! Each recurses on its structural children. A ternary's resulting
//! type is taken from the then-branch (MVP — a real unifier would
//! reconcile both branches). A block-expression's type is `Unit`
//! for now; once we lift the trailing expression statement into
//! [`HirBlock.result`](axle_hir::HirBlock::result) the type will
//! become that of the tail.

use super::super::ctx::LowerCtx;
use super::super::stmt::block;
use super::convert_expression;
use crate::assignability::AssignContext;
use crate::error::SemanticError;
use axle_ast::statement::Block as AstBlock;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirConditional, HirExpr, HirExprKind, HirType};

pub fn block_expr(ctx: &mut LowerCtx, body: &AstBlock, span: Span) -> HirExpr {
    let hb = block::convert(ctx, body);
    // If the block lifted a trailing expression into `hb.result`,
    // the whole block-expression inherits that type. Empty /
    // statement-only blocks stay `Unit`.
    let ty = hb
        .result
        .as_ref()
        .map(|r| r.ty.clone())
        .unwrap_or(HirType::Unit);
    ctx.make_expr(span, ty, HirExprKind::Block(Box::new(hb)))
}

pub fn async_block(ctx: &mut LowerCtx, body: &AstBlock, span: Span) -> HirExpr {
    let hb = block::convert(ctx, body);
    ctx.make_expr(
        span,
        HirType::AsyncFuture(Box::new(HirType::Unit)),
        HirExprKind::AsyncBlock(Box::new(hb)),
    )
}

pub fn ternary(
    ctx: &mut LowerCtx,
    condition: &AstExpression,
    then_expr: &AstExpression,
    else_expr: &AstExpression,
    span: Span,
) -> HirExpr {
    let cond = convert_expression(ctx, condition);
    // Ported from pass2_resolution::expr_ternary: the condition must
    // be a boolean, and both branches must produce compatible types.
    if !matches!(cond.ty, HirType::Bool) {
        ctx.err(SemanticError::type_mismatch(
            format!("Ternary condition must be boolean, got {:?}", cond.ty),
            cond.span,
        ));
    }
    let t = convert_expression(ctx, then_expr);
    let e = convert_expression(ctx, else_expr);
    if !ctx.is_assignable_in(&t.ty, &e.ty, AssignContext::TernaryBranch) {
        let then_ty = ctx.pretty_type(&t.ty);
        let else_ty = ctx.pretty_type(&e.ty);
        ctx.err(SemanticError::ternary_branch_mismatch(
            &then_ty, &else_ty, span,
        ));
    }
    let ty = t.ty.clone();
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Ternary(HirConditional {
            cond: Box::new(cond),
            then_expr: Box::new(t),
            else_expr: Box::new(e),
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i64) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    fn bool_ast(b: bool) -> Expression {
        Expression::new(ExpressionKind::BoolLiteral(b), sp(), NodeId::new(0))
    }

    #[test]
    fn block_expression_types_as_unit() {
        let mut ctx = LowerCtx::new();
        let e = block_expr(&mut ctx, &AstBlock::empty(sp()), sp());
        assert_eq!(e.ty, HirType::Unit);
        assert!(matches!(e.kind, HirExprKind::Block(_)));
    }

    #[test]
    fn async_block_wraps_in_async_future() {
        let mut ctx = LowerCtx::new();
        let e = async_block(&mut ctx, &AstBlock::empty(sp()), sp());
        let HirType::AsyncFuture(_) = e.ty else {
            panic!("expected AsyncFuture");
        };
        assert!(matches!(e.kind, HirExprKind::AsyncBlock(_)));
    }

    #[test]
    fn ternary_takes_then_branch_type() {
        let mut ctx = LowerCtx::new();
        let e = ternary(&mut ctx, &bool_ast(true), &int(1), &int(2), sp());
        assert_eq!(e.ty, HirType::I32);
        assert!(matches!(e.kind, HirExprKind::Ternary(_)));
    }
}
