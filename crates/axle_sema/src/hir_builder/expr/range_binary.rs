//! Range operators: `a..b` / `a..=b`.
//!
//! Both produce a `HirType::Range(T)` where `T` is the operand
//! type. The `inclusive` flag on the HIR variant distinguishes the
//! two.

use super::super::ctx::LowerCtx;
use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirRangeBinary, HirType};

pub fn check(ctx: &mut LowerCtx, inclusive: bool, lo: HirExpr, hi: HirExpr, span: Span) -> HirExpr {
    // Audit AUDIT_MAINTENANCE_AXLE_v2 § 13.1.7 — both bounds must be
    // numeric and share the same type. Without these checks codegen
    // would later trip on `coerce_numeric` for non-numeric ops, with
    // a span-less internal error.
    if !lo.ty.is_numeric() {
        ctx.err(SemanticError::type_mismatch(
            format!(
                "Range bound must be numeric, got {} on the lower side",
                ctx.pretty_type(&lo.ty)
            ),
            lo.span,
        ));
    }
    if !hi.ty.is_numeric() {
        ctx.err(SemanticError::type_mismatch(
            format!(
                "Range bound must be numeric, got {} on the upper side",
                ctx.pretty_type(&hi.ty)
            ),
            hi.span,
        ));
    }
    if lo.ty.is_numeric() && hi.ty.is_numeric() && lo.ty != hi.ty {
        ctx.err(SemanticError::type_mismatch(
            format!(
                "Range bounds must share a numeric type: lower is {}, upper is {}",
                ctx.pretty_type(&lo.ty),
                ctx.pretty_type(&hi.ty)
            ),
            span,
        ));
    }

    let ty = HirType::Range(Box::new(lo.ty.clone()));
    ctx.make_expr(
        span,
        ty,
        HirExprKind::RangeBinary(HirRangeBinary {
            inclusive,
            lo: Box::new(lo),
            hi: Box::new(hi),
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::super::literals;
    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn exclusive_range_of_i32() {
        let mut ctx = LowerCtx::new();
        let lo = literals::int_literal(&mut ctx, 0, sp());
        let hi = literals::int_literal(&mut ctx, 10, sp());
        let e = check(&mut ctx, false, lo, hi, sp());
        assert_eq!(e.ty, HirType::Range(Box::new(HirType::I32)));
        assert!(matches!(
            e.kind,
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: false,
                ..
            })
        ));
    }

    #[test]
    fn inclusive_range_flag() {
        let mut ctx = LowerCtx::new();
        let lo = literals::int_literal(&mut ctx, 0, sp());
        let hi = literals::int_literal(&mut ctx, 10, sp());
        let e = check(&mut ctx, true, lo, hi, sp());
        assert!(matches!(
            e.kind,
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: true,
                ..
            })
        ));
    }
}
