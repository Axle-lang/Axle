//! Arithmetic binary operators: `+ - * / %`.
//!
//! The operands must both be numeric; the result type is their
//! promoted-numeric join so `1 + 1.5` types as `F64` instead of
//! the LHS's `I32`. The promotion helper lives on
//! [`crate::assignability::promote_numeric`] — shared with the
//! `cmp_binary` path so widening stays consistent.

use super::super::ctx::LowerCtx;
use crate::assignability::promote_numeric;
use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::{ArithOp, HirArithBinary, HirExpr, HirExprKind, HirType};

pub fn check(ctx: &mut LowerCtx, op: ArithOp, lhs: HirExpr, rhs: HirExpr, span: Span) -> HirExpr {
    // Reject obvious primitive mismatches (`"str" * 2`, `10 - "5"`).
    // String+anything goes through StringConcat, not ArithBinary, so
    // a non-numeric landing here is a real error.
    if !is_numeric_or_deferred(&lhs.ty) || !is_numeric_or_deferred(&rhs.ty) {
        let l = ctx.pretty_type(&lhs.ty);
        let r = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::arithmetic_non_numeric(&l, &r, span));
    }
    // Reject `_ / 0` and `_ % 0` when the divisor is a literal zero —
    // the alternative is a SIGFPE at runtime. Non-literal zero divisors
    // are not analysed (would need flow-sensitive value tracking).
    if matches!(op, ArithOp::Div | ArithOp::Mod) && is_literal_zero(&rhs) {
        ctx.err(SemanticError::division_by_zero(span));
    }
    // Promote to the wider of the two operand types. Falls back to
    // the LHS type when either side is non-numeric (already
    // diagnosed) so an `Error`-tainted subtree doesn't spawn follow-on
    // cascades.
    let ty = promote_numeric(&lhs.ty, &rhs.ty).unwrap_or_else(|| lhs.ty.clone());
    ctx.make_expr(
        span,
        ty,
        HirExprKind::ArithBinary(HirArithBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }),
    )
}

/// Accept numeric types and known placeholders so we don't
/// double-fire on earlier errors. `Unit` is treated as "this
/// expression already produced a diagnostic" — skip.
fn is_numeric_or_deferred(ty: &HirType) -> bool {
    ty.is_numeric() || matches!(ty, HirType::Unit | HirType::Error)
}

/// `true` iff `e` is a literal `0` (int) or `0.0` (float). Used by
/// the div / mod check to flag obvious zero divisors.
fn is_literal_zero(e: &HirExpr) -> bool {
    match &e.kind {
        HirExprKind::IntLiteral(0) => true,
        HirExprKind::FloatLiteral(v) => *v == 0.0,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::literals;
    use super::*;
    use axle_hir::HirType;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn add_i32_preserves_i32() {
        let mut ctx = LowerCtx::new();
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

    // Regression: mixing int and float must widen to the float,
    // not silently carry the LHS integer type.
    #[test]
    fn int_plus_float_widens_to_f64() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::int_literal(&mut ctx, 1, sp());
        let rhs = literals::float_literal(&mut ctx, 1.5, sp());
        let e = check(&mut ctx, ArithOp::Add, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::F64);
    }

    #[test]
    fn i8_plus_i64_widens_to_i64() {
        let mut ctx = LowerCtx::new();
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
