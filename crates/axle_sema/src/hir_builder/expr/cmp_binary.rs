//! Comparison operators: `== != < <= > >=`. Result is always `Bool`.
//!
//! Audit §5.1 splits equality (`==`, `!=`) from ordering (`<`, …)
//! because the typing rules differ — equality works on any two
//! same-typed values, ordering requires an ordered domain. Both
//! share a HIR variant.

use super::super::ctx::SemaCtx;
use axle_common::Span;
use axle_hir::{CmpOp, HirExpr, HirExprKind, HirType};

pub fn equality(
    ctx: &mut SemaCtx,
    op: CmpOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    build(ctx, op, lhs, rhs, span)
}

pub fn ordering(
    ctx: &mut SemaCtx,
    op: CmpOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    build(ctx, op, lhs, rhs, span)
}

fn build(
    ctx: &mut SemaCtx,
    op: CmpOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::Bool,
        HirExprKind::CmpBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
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
    fn lt_returns_bool() {
        let mut ctx = SemaCtx::new();
        let lhs = literals::int_literal(&mut ctx, 1, sp());
        let rhs = literals::int_literal(&mut ctx, 2, sp());
        let e = ordering(&mut ctx, CmpOp::Less, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::Bool);
        assert!(matches!(
            e.kind,
            HirExprKind::CmpBinary {
                op: CmpOp::Less,
                ..
            }
        ));
    }
}
