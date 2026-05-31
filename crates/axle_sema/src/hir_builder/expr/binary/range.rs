//! Range operators: `a..b` / `a..=b`.
//!
//! Both produce a `HirType::Range(T)` where `T` is the operand
//! type. The `inclusive` flag on the HIR variant distinguishes the
//! two.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirRangeBinary, HirType};

pub(crate) fn check(
    ctx: &mut LowerCtx,
    inclusive: bool,
    lo: HirExpr,
    hi: HirExpr,
    span: Span,
) -> HirExpr {
    // Both bounds must be numeric and share the same type. Without
    // these checks codegen would later trip on `coerce_numeric` for
    // non-numeric ops, with a span-less internal error.
    if !lo.ty.is_numeric() {
        let found = ctx.pretty_type(&lo.ty);
        ctx.err(SemanticError::range_bound_not_numeric_lo(&found, lo.span));
    }
    if !hi.ty.is_numeric() {
        let found = ctx.pretty_type(&hi.ty);
        ctx.err(SemanticError::range_bound_not_numeric_hi(&found, hi.span));
    }
    if lo.ty.is_numeric() && hi.ty.is_numeric() && lo.ty != hi.ty {
        let lo_pretty = ctx.pretty_type(&lo.ty);
        let hi_pretty = ctx.pretty_type(&hi.ty);
        ctx.err(SemanticError::range_bounds_type_mismatch(
            &lo_pretty, &hi_pretty, span,
        ));
    }

    let ty = HirType::Range(Box::new(lo.ty.clone()));
    // Default signedness — `analysis::range_signedness` overrides
    // for ranges whose both bounds are provably ≥ 0.
    ctx.make_expr(
        span,
        ty,
        HirExprKind::RangeBinary(HirRangeBinary {
            inclusive,
            lo: Box::new(lo),
            hi: Box::new(hi),
            signedness: axle_hir::RangeSignedness::default(),
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_builder::expr::leaves::literals;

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
