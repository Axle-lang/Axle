//! Arithmetic binary operators: `+ - * / %`.
//!
//! Audit §5.1. The operands must both be numeric; the result type is
//! their promoted-numeric join so `1 + 1.5` types as `F64` instead of
//! the LHS's `I32` (audit D3 / BUG-SEMA-08). The promotion helper
//! lives on [`crate::assignability::promote_numeric`] — shared with
//! the `cmp_binary` path so widening stays consistent.

use super::super::ctx::SemaCtx;
use crate::assignability::promote_numeric;
use crate::error::SemanticError;
use axle_common::Span;
use axle_hir::{ArithOp, HirArithBinary, HirExpr, HirExprKind, HirType};

pub fn check(
    ctx: &mut SemaCtx,
    op: ArithOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    // Reject the obvious primitive mismatches that the AST path
    // used to catch (`"str" * 2`, `10 - "5"`, etc.). String+anything
    // goes through StringConcat, not ArithBinary, so if a non-
    // numeric lands here it's a real error. Ported from
    // pass2_resolution::expr_binary_arith.
    if !is_numeric_or_deferred(&lhs.ty) || !is_numeric_or_deferred(&rhs.ty) {
        ctx.err(SemanticError::type_mismatch(
            format!(
                "Arithmetic operator requires numeric operands, got {:?} and {:?}",
                lhs.ty, rhs.ty
            ),
            span,
        ));
    }
    // Promote to the wider of the two operand types. Falls back to
    // the LHS type when either side is non-numeric (already
    // diagnosed) so an `Error`-tainted subtree doesn't spawn follow-on
    // cascades.
    let ty = promote_numeric(&lhs.ty, &rhs.ty).unwrap_or_else(|| lhs.ty.clone());
    ctx.make_expr(span, ty, HirExprKind::ArithBinary(HirArithBinary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
    }))
}

/// Accept numeric types and known placeholders so we don't
/// double-fire on earlier errors. `Unit` is treated as "this
/// expression already produced a diagnostic" — skip.
fn is_numeric_or_deferred(ty: &HirType) -> bool {
    ty.is_numeric() || matches!(ty, HirType::Unit | HirType::Error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::literals;
    use axle_hir::HirType;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn add_i32_preserves_i32() {
        let mut ctx = SemaCtx::new();
        let lhs = literals::int_literal(&mut ctx, 1, sp());
        let rhs = literals::int_literal(&mut ctx, 2, sp());
        let e = check(&mut ctx, ArithOp::Add, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::I32);
        assert!(matches!(
            e.kind,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Add,
                ..
            })
        ));
    }

    // Regression for BUG-SEMA-08 — mixing int and float must widen
    // to the float, not silently carry the LHS integer type.
    #[test]
    fn int_plus_float_widens_to_f64() {
        let mut ctx = SemaCtx::new();
        let lhs = literals::int_literal(&mut ctx, 1, sp());
        let rhs = literals::float_literal(&mut ctx, 1.5, sp());
        let e = check(&mut ctx, ArithOp::Add, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::F64);
    }

    #[test]
    fn i8_plus_i64_widens_to_i64() {
        let mut ctx = SemaCtx::new();
        let lhs = HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::I8,
            HirExprKind::IntLiteral(1),
        );
        let rhs = HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::IntLiteral(2),
        );
        let e = check(&mut ctx, ArithOp::Add, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::I64);
    }
}
