//! `x = v`, `x += v`, `x++`, `++x`, `x--`, `--x`.
//!
//! Each builds on [`lvalue::convert`](super::lvalue::convert) to
//! lower the target, then emits the matching HIR variant. Compound
//! assignment only allows the arithmetic family — bitwise / shift
//! compound forms (`|=`, `&=`, `<<=`, …) don't have a dedicated HIR
//! variant, so for now they desugar into a full `Assign` whose
//! right-hand side is the corresponding `BitBinary`. The AST value
//! expression is walked once on each path.

use super::super::ctx::SemaCtx;
use super::convert_expression;
use super::lvalue;
use axle_ast::expression::BinaryOp as AstBinaryOp;
use axle_ast::Expression as AstExpression;
use axle_common::Span;
use axle_hir::{ArithOp, BitOp, HirExpr, HirExprKind, HirLValue, HirType, IncDecOp};

pub fn assign(
    ctx: &mut SemaCtx,
    target: &AstExpression,
    value: &AstExpression,
    span: Span,
) -> HirExpr {
    let lv = lvalue::convert(ctx, target);
    let rhs = convert_expression(ctx, value);
    let ty = rhs.ty.clone();
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::Assign {
            target: lv,
            value: Box::new(rhs),
        },
    )
}

pub fn compound(
    ctx: &mut SemaCtx,
    target: &AstExpression,
    op: &AstBinaryOp,
    value: &AstExpression,
    span: Span,
) -> HirExpr {
    let lv = lvalue::convert(ctx, target);
    let rhs = convert_expression(ctx, value);

    if let Some(arith) = classify_arith(op) {
        let ty = rhs.ty.clone();
        return HirExpr::new(
            ctx.alloc_hir_node_id(),
            span,
            ty,
            HirExprKind::Compound {
                op: arith,
                target: lv,
                value: Box::new(rhs),
            },
        );
    }

    if let Some(bit) = classify_bit(op) {
        // Desugar `x |= v` into `x = lhs BitBinary v` where `lhs` is
        // the target read as an expression. We need an `HirExpr`
        // version of the target; re-convert by hand.
        let target_expr = convert_expression(ctx, target);
        let ty = target_expr.ty.clone();
        let bit_binop = HirExpr::new(
            ctx.alloc_hir_node_id(),
            span,
            ty.clone(),
            HirExprKind::BitBinary {
                op: bit,
                lhs: Box::new(target_expr),
                rhs: Box::new(rhs),
            },
        );
        return HirExpr::new(
            ctx.alloc_hir_node_id(),
            span,
            ty,
            HirExprKind::Assign {
                target: lv,
                value: Box::new(bit_binop),
            },
        );
    }

    // Any operator that isn't arith or bit is not a legal compound
    // form; emit an error expression.
    HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit)
}

pub fn inc_dec(
    ctx: &mut SemaCtx,
    target: &AstExpression,
    op: IncDecOp,
    span: Span,
) -> HirExpr {
    let lv = lvalue::convert(ctx, target);
    let ty = lvalue_type(&lv);
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::IncDec { target: lv, op },
    )
}

fn classify_arith(op: &AstBinaryOp) -> Option<ArithOp> {
    Some(match op {
        AstBinaryOp::Add => ArithOp::Add,
        AstBinaryOp::Sub => ArithOp::Sub,
        AstBinaryOp::Mul => ArithOp::Mul,
        AstBinaryOp::Div => ArithOp::Div,
        AstBinaryOp::Mod => ArithOp::Mod,
        _ => return None,
    })
}

fn classify_bit(op: &AstBinaryOp) -> Option<BitOp> {
    Some(match op {
        AstBinaryOp::BitAnd => BitOp::And,
        AstBinaryOp::BitOr => BitOp::Or,
        AstBinaryOp::BitXor => BitOp::Xor,
        AstBinaryOp::ShiftLeft => BitOp::Shl,
        AstBinaryOp::ShiftRight => BitOp::Shr,
        _ => return None,
    })
}

/// Best-effort type for an lvalue — used by IncDec which doesn't
/// carry a separate expression whose type we could peel.
fn lvalue_type(_lv: &HirLValue) -> HirType {
    // MVP: we don't have the type of each lvalue variant on hand
    // (Local/Param types live in scope, Field/Index need layout
    // info we haven't populated yet). `I32` is the overwhelmingly
    // common case for `x++` / `x--`; a later pass can refine.
    HirType::I32
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::scope::{Symbol, SymbolKind};
    use axle_ast::{Expression, ExpressionKind, NodeId};
    use axle_hir::{HirType, LocalId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i64) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    fn ident(name: &str) -> Expression {
        Expression::new(
            ExpressionKind::Identifier(name.into()),
            sp(),
            NodeId::new(0),
        )
    }

    fn declare(ctx: &mut SemaCtx, name: &str, id: u32, ty: HirType) {
        ctx.scope.declare(
            name.into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(id)),
                ty,
            },
        );
    }

    #[test]
    fn plain_assign_of_int_literal_to_local() {
        let mut ctx = SemaCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = assign(&mut ctx, &ident("x"), &int(42), sp());
        assert_eq!(e.ty, HirType::I32);
        let HirExprKind::Assign { target, .. } = e.kind else {
            panic!();
        };
        assert!(matches!(target, HirLValue::Local(id) if id.0 == 1));
    }

    #[test]
    fn arith_compound_produces_compound_variant() {
        let mut ctx = SemaCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = compound(&mut ctx, &ident("x"), &AstBinaryOp::Add, &int(1), sp());
        let HirExprKind::Compound { op, .. } = e.kind else {
            panic!();
        };
        assert_eq!(op, ArithOp::Add);
    }

    #[test]
    fn bit_compound_desugars_to_assign_of_bit_binary() {
        let mut ctx = SemaCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = compound(&mut ctx, &ident("x"), &AstBinaryOp::BitOr, &int(1), sp());
        let HirExprKind::Assign { value, .. } = e.kind else {
            panic!("expected desugared Assign");
        };
        assert!(matches!(value.kind, HirExprKind::BitBinary { op: BitOp::Or, .. }));
    }

    #[test]
    fn inc_dec_carries_op_flag() {
        let mut ctx = SemaCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = inc_dec(&mut ctx, &ident("x"), IncDecOp::PostInc, sp());
        let HirExprKind::IncDec { op, .. } = e.kind else {
            panic!();
        };
        assert_eq!(op, IncDecOp::PostInc);
    }
}
