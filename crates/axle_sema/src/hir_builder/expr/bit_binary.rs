//! Bitwise / shift operators: `& | ^ << >>`.
//!
//! Integer-only. Result carries the left operand's type (MVP; real
//! widening will match the arithmetic rules in a later commit).

use super::super::ctx::SemaCtx;
use axle_common::Span;
use axle_hir::{BitOp, HirBitBinary, HirExpr, HirExprKind};

pub fn check(
    ctx: &mut SemaCtx,
    op: BitOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    let ty = lhs.ty.clone();
    ctx.make_expr(span, ty, HirExprKind::BitBinary(HirBitBinary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
    }))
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
    fn and_preserves_i32() {
        let mut ctx = SemaCtx::new();
        let lhs = literals::int_literal(&mut ctx, 0xff, sp());
        let rhs = literals::int_literal(&mut ctx, 0x0f, sp());
        let e = check(&mut ctx, BitOp::And, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::I32);
        assert!(matches!(
            e.kind,
            HirExprKind::BitBinary(HirBitBinary {
                op: BitOp::And,
                ..
            })
        ));
    }
}
