//! Range operators: `a..b` / `a..=b`.
//!
//! Both produce a `HirType::Range(T)` where `T` is the operand
//! type. The `inclusive` flag on the HIR variant distinguishes the
//! two.

use super::super::ctx::SemaCtx;
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

pub fn check(
    ctx: &mut SemaCtx,
    inclusive: bool,
    lo: HirExpr,
    hi: HirExpr,
    span: Span,
) -> HirExpr {
    let ty = HirType::Range(Box::new(lo.ty.clone()));
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::RangeBinary {
            inclusive,
            lo: Box::new(lo),
            hi: Box::new(hi),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::literals;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn exclusive_range_of_i32() {
        let mut ctx = SemaCtx::new();
        let lo = literals::int_literal(&mut ctx, 0, sp());
        let hi = literals::int_literal(&mut ctx, 10, sp());
        let e = check(&mut ctx, false, lo, hi, sp());
        assert_eq!(e.ty, HirType::Range(Box::new(HirType::I32)));
        assert!(matches!(
            e.kind,
            HirExprKind::RangeBinary {
                inclusive: false,
                ..
            }
        ));
    }

    #[test]
    fn inclusive_range_flag() {
        let mut ctx = SemaCtx::new();
        let lo = literals::int_literal(&mut ctx, 0, sp());
        let hi = literals::int_literal(&mut ctx, 10, sp());
        let e = check(&mut ctx, true, lo, hi, sp());
        assert!(matches!(
            e.kind,
            HirExprKind::RangeBinary {
                inclusive: true,
                ..
            }
        ));
    }
}
