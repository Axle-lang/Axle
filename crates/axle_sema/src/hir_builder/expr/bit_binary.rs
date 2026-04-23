//! Bitwise / shift operators: `& | ^ << >>`.
//!
//! Audit D5 / BUG-SEMA-06: both operands must be integer types.
//! Floats, booleans, strings, pointers — all rejected with E0001 so
//! codegen's `ops::bit` (which assumes `into_int_value()`) can't
//! crash on an ill-typed operand. Already-errored subtrees (`Unit` /
//! `Error`) pass through without a duplicate diagnostic.

use super::super::ctx::SemaCtx;
use crate::error::SemanticError;
use axle_common::Span;
use axle_hir::{BitOp, HirBitBinary, HirExpr, HirExprKind, HirType};

pub fn check(
    ctx: &mut SemaCtx,
    op: BitOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    if !is_integer_or_deferred(&lhs.ty) || !is_integer_or_deferred(&rhs.ty) {
        ctx.err(SemanticError::type_mismatch(
            format!(
                "Bitwise operator requires integer operands, got {} and {}",
                ctx.pretty_type(&lhs.ty),
                ctx.pretty_type(&rhs.ty)
            ),
            span,
        ));
    }
    let ty = lhs.ty.clone();
    ctx.make_expr(span, ty, HirExprKind::BitBinary(HirBitBinary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
    }))
}

fn is_integer_or_deferred(ty: &HirType) -> bool {
    ty.is_integer() || matches!(ty, HirType::Unit | HirType::Error)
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
