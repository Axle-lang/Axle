//! AST unary expression → HIR `Unary`.
//!
//! The operand is converted first (recurses through the dispatcher),
//! then the AST's `UnaryOp` is translated to its HIR counterpart.
//!
//! Operator / operand-type compatibility:
//! - `Neg`        — accepts any numeric type.
//! - `LogicalNot` — accepts `Bool` only. `!42` is rejected.
//! - `BitNot`     — accepts integer types only.
//!
//! `Unit` / `Error` operands skip the check so already-errored
//! subtrees don't produce duplicate diagnostics.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_ast::expression::UnaryOp as AstUnaryOp;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType, HirUnaryExpr, UnaryOp};

pub(crate) fn check(
    ctx: &mut LowerCtx,
    op: &AstUnaryOp,
    operand: &AstExpression,
    span: Span,
) -> HirExpr {
    let hir_operand = crate::hir_builder::expr::convert_expression(ctx, operand);
    let hir_op = translate_op(op);
    check_operand_ty(ctx, hir_op, &hir_operand.ty, span);
    // `LogicalNot` always yields `Bool`, even on an invalid operand
    // (`!42`): the diagnostic is already emitted, and a `Bool` recovery
    // type keeps the surrounding boolean context from cascading on the
    // operand's `i32`. `Neg` / `BitNot` preserve the operand's type.
    let ty = match hir_op {
        UnaryOp::LogicalNot => HirType::Bool,
        UnaryOp::Neg | UnaryOp::BitNot => hir_operand.ty.clone(),
    };
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Unary(HirUnaryExpr {
            op: hir_op,
            operand: Box::new(hir_operand),
        }),
    )
}

fn check_operand_ty(ctx: &mut LowerCtx, op: UnaryOp, ty: &HirType, span: Span) {
    if matches!(ty, HirType::Unit | HirType::Error) {
        // Already-errored upstream; don't cascade.
        return;
    }
    // `-x` on an unsigned type reads as "minus five" and computes four
    // billion. It is well-defined — Axle's integer ops wrap — and that is
    // exactly why it is refused rather than left alone: the answer is not
    // wrong, the spelling is, and no diagnostic downstream would ever mention
    // it. `~x` stays legal on unsigned, and is the useful one (`~(0 as u64)`
    // is `u64::MAX`).
    if matches!(op, UnaryOp::Neg) && ty.int_kind().is_some_and(|k| !k.is_signed()) {
        let ty_p = ctx.pretty_type(ty);
        ctx.err(SemanticError::negate_unsigned(&ty_p, span));
        return;
    }
    let ok = match op {
        UnaryOp::Neg => ty.is_numeric(),
        UnaryOp::LogicalNot => matches!(ty, HirType::Bool),
        UnaryOp::BitNot => ty.is_integer(),
    };
    if !ok {
        let ty_p = ctx.pretty_type(ty);
        ctx.err(SemanticError::unary_invalid_operand(
            op_symbol(op),
            &ty_p,
            span,
        ));
    }
}

fn op_symbol(op: UnaryOp) -> &'static str {
    match op {
        UnaryOp::Neg => "-",
        UnaryOp::LogicalNot => "!",
        UnaryOp::BitNot => "~",
    }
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
        let mut ctx = LowerCtx::new();
        let operand = Expression::new(ExpressionKind::IntLiteral(5), sp(), NodeId::new(0));
        let hir = check(&mut ctx, &AstUnaryOp::Negate, &operand, sp());
        assert_eq!(hir.ty, HirType::I32);
        match hir.kind {
            HirExprKind::Unary(u) if u.op == UnaryOp::Neg => {
                assert!(matches!(u.operand.kind, HirExprKind::IntLiteral(5)))
            }
            other => panic!("unexpected: {:?}", other),
        }
    }

    #[test]
    fn logical_not_preserves_bool() {
        let mut ctx = LowerCtx::new();
        let operand = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let hir = check(&mut ctx, &AstUnaryOp::LogicalNot, &operand, sp());
        assert_eq!(hir.ty, HirType::Bool);
        assert!(matches!(
            hir.kind,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::LogicalNot,
                ..
            })
        ));
    }

    // Regression: `!42` must diagnose.
    #[test]
    fn logical_not_on_int_errors() {
        let mut ctx = LowerCtx::new();
        let operand = Expression::new(ExpressionKind::IntLiteral(42), sp(), NodeId::new(0));
        let _ = check(&mut ctx, &AstUnaryOp::LogicalNot, &operand, sp());
        assert!(!ctx.errors.is_empty());
    }

    #[test]
    fn negate_on_bool_errors() {
        let mut ctx = LowerCtx::new();
        let operand = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let _ = check(&mut ctx, &AstUnaryOp::Negate, &operand, sp());
        assert!(!ctx.errors.is_empty());
    }

    #[test]
    fn bit_not_on_bool_errors() {
        let mut ctx = LowerCtx::new();
        let operand = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let _ = check(&mut ctx, &AstUnaryOp::BitNot, &operand, sp());
        assert!(!ctx.errors.is_empty());
    }

    #[test]
    fn bit_not_preserves_operand_type() {
        let mut ctx = LowerCtx::new();
        let operand = Expression::new(ExpressionKind::IntLiteral(0xff), sp(), NodeId::new(0));
        let hir = check(&mut ctx, &AstUnaryOp::BitNot, &operand, sp());
        assert_eq!(hir.ty, HirType::I32);
        assert!(matches!(
            hir.kind,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::BitNot,
                ..
            })
        ));
    }
}
