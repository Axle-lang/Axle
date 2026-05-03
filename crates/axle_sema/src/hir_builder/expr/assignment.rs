//! `x = v`, `x += v`, `x++`, `++x`, `x--`, `--x`.
//!
//! Each builds on [`lvalue::convert`](super::lvalue::convert) to
//! lower the target, then emits the matching HIR variant. Compound
//! assignment only allows the arithmetic family — bitwise / shift
//! compound forms (`|=`, `&=`, `<<=`, …) don't have a dedicated HIR
//! variant, so for now they desugar into a full `Assign` whose
//! right-hand side is the corresponding `BitBinary`. The AST value
//! expression is walked once on each path.

use super::super::ctx::LowerCtx;
use super::convert_expression;
use super::lvalue;
use crate::assignability::AssignContext;
use crate::error::SemanticError;
use axle_ast::expression::BinaryOp as AstBinaryOp;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{
    ArithOp, BitOp, HirAssignExpr, HirBitBinary, HirCompoundExpr, HirExpr, HirExprKind,
    HirIncDecExpr, HirLValue, HirType, IncDecOp,
};

pub fn assign(
    ctx: &mut LowerCtx,
    target: &AstExpression,
    value: &AstExpression,
    span: Span,
) -> HirExpr {
    let lv = lvalue::convert(ctx, target);
    let rhs = convert_expression(ctx, value);
    // The expression type of an assignment is the *target* type,
    // not the RHS: `int_field = 42` where `int_field: i64` must
    // surface as `i64`, not the `i32` of the literal.
    let lv_ty = lvalue_type(ctx, &lv);
    if !ctx.is_assignable_in(&rhs.ty, &lv_ty, AssignContext::VariableInit) {
        let rhs_p = ctx.pretty_type(&rhs.ty);
        let lv_p = ctx.pretty_type(&lv_ty);
        ctx.err(SemanticError::assignment_type_mismatch(&rhs_p, &lv_p, span));
    }
    ctx.make_expr(
        span,
        lv_ty,
        HirExprKind::Assign(HirAssignExpr {
            target: lv,
            value: Box::new(rhs),
        }),
    )
}

pub fn compound(
    ctx: &mut LowerCtx,
    target: &AstExpression,
    op: &AstBinaryOp,
    value: &AstExpression,
    span: Span,
) -> HirExpr {
    let lv = lvalue::convert(ctx, target);
    let rhs = convert_expression(ctx, value);

    if let Some(arith) = classify_arith(op) {
        // Same target-type rule as plain `assign` — `x += y`
        // reports `x`'s type, not `y`'s.
        let ty = lvalue_type(ctx, &lv);
        // Mirror `assign`'s assignability gate: `s += 42` where
        // `s : String` was previously accepted silently.
        if !ctx.is_assignable_in(&rhs.ty, &ty, AssignContext::VariableInit) {
            let rhs_p = ctx.pretty_type(&rhs.ty);
            let lv_p = ctx.pretty_type(&ty);
            ctx.err(SemanticError::assignment_type_mismatch(&rhs_p, &lv_p, span));
        }
        return ctx.make_expr(
            span,
            ty,
            HirExprKind::Compound(HirCompoundExpr {
                op: arith,
                target: lv,
                value: Box::new(rhs),
            }),
        );
    }

    if let Some(bit) = classify_bit(op) {
        // Desugar `x |= v` into `x = lhs BitBinary v` where `lhs` is
        // the target read as an expression. We need an `HirExpr`
        // version of the target; re-convert by hand.
        let target_expr = convert_expression(ctx, target);
        let ty = lvalue_type(ctx, &lv);
        if !ctx.is_assignable_in(&rhs.ty, &ty, AssignContext::VariableInit) {
            let rhs_p = ctx.pretty_type(&rhs.ty);
            let lv_p = ctx.pretty_type(&ty);
            ctx.err(SemanticError::assignment_type_mismatch(&rhs_p, &lv_p, span));
        }
        let bit_binop = ctx.make_expr(
            span,
            ty.clone(),
            HirExprKind::BitBinary(HirBitBinary {
                op: bit,
                lhs: Box::new(target_expr),
                rhs: Box::new(rhs),
            }),
        );
        return ctx.make_expr(
            span,
            ty,
            HirExprKind::Assign(HirAssignExpr {
                target: lv,
                value: Box::new(bit_binop),
            }),
        );
    }

    // Any operator that isn't arith or bit is not a legal compound
    // form; emit an error expression.
    ctx.make_error(span, HirType::Unit)
}

pub fn inc_dec(ctx: &mut LowerCtx, target: &AstExpression, op: IncDecOp, span: Span) -> HirExpr {
    let lv = lvalue::convert(ctx, target);
    let ty = lvalue_type(ctx, &lv);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::IncDec(HirIncDecExpr { target: lv, op }),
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

/// Real walk of a [`HirLValue`] to determine its type. Used by
/// `assign` / `compound` / `inc_dec` so the result expression is
/// typed from the lvalue rather than a hardcoded `I32`.
///
/// * `Local(id)` / `Param(id)` — looked up in scope via
///   [`ScopeEnv::type_of_local`] / [`type_of_param`]. Unknown IDs
///   fall back to `HirType::Unit` (an upstream error path dropped
///   the binding; caller already emitted a diagnostic).
/// * `Field { origin, index, .. }` — indexed into
///   `naming.sigs.field_layouts[origin]`.
/// * `Index { receiver, .. }` — element type of `receiver.ty`
///   (peeling `HeapOwned` / `HeapShared` / `Borrow` / `Array` / `ArenaRef`
///   wrappers to find the element).
/// * `Deref(inner)` — peels one pointer wrapper of `inner.ty`.
/// * `Error` — already-errored placeholder, type is `Unit`.
pub(crate) fn lvalue_type(ctx: &LowerCtx, lv: &HirLValue) -> HirType {
    match lv {
        HirLValue::Local(id) => ctx.scope.type_of_local(*id).unwrap_or(HirType::Unit),
        HirLValue::Param(id) => ctx.scope.type_of_param(*id).unwrap_or(HirType::Unit),
        HirLValue::Field { origin, index, .. } => ctx
            .naming
            .sigs
            .field_layouts
            .get(origin)
            .and_then(|layout| layout.get(*index as usize))
            .map(|entry| entry.ty.clone())
            .unwrap_or(HirType::Unit),
        HirLValue::Index { receiver, .. } => receiver
            .ty
            .peel_indexable()
            .cloned()
            .unwrap_or(HirType::Unit),
        HirLValue::Deref(inner) => inner.ty.peel_pointer().cloned().unwrap_or(HirType::Unit),
        HirLValue::Error => HirType::Unit,
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::scope::{Symbol, SymbolKind};
    use super::*;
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

    fn declare(ctx: &mut LowerCtx, name: &str, id: u32, ty: HirType) {
        ctx.scope.declare(
            name.into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(id)),
                ty,
                mutability: axle_ast::Mutability::Mutable,
            },
        );
    }

    #[test]
    fn plain_assign_of_int_literal_to_local() {
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = assign(&mut ctx, &ident("x"), &int(42), sp());
        assert_eq!(e.ty, HirType::I32);
        let HirExprKind::Assign(a) = e.kind else {
            panic!();
        };
        assert!(matches!(a.target, HirLValue::Local(id) if id.0 == 1));
    }

    #[test]
    fn arith_compound_produces_compound_variant() {
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = compound(&mut ctx, &ident("x"), &AstBinaryOp::Add, &int(1), sp());
        let HirExprKind::Compound(c) = e.kind else {
            panic!();
        };
        assert_eq!(c.op, ArithOp::Add);
    }

    #[test]
    fn bit_compound_desugars_to_assign_of_bit_binary() {
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = compound(&mut ctx, &ident("x"), &AstBinaryOp::BitOr, &int(1), sp());
        let HirExprKind::Assign(a) = e.kind else {
            panic!("expected desugared Assign");
        };
        assert!(matches!(
            a.value.kind,
            HirExprKind::BitBinary(HirBitBinary { op: BitOp::Or, .. })
        ));
    }

    #[test]
    fn inc_dec_carries_op_flag() {
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = inc_dec(&mut ctx, &ident("x"), IncDecOp::PostInc, sp());
        let HirExprKind::IncDec(d) = e.kind else {
            panic!();
        };
        assert_eq!(d.op, IncDecOp::PostInc);
    }
}
