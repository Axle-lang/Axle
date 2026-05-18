//! Bitwise / shift operators: `& | ^ << >>`.
//!
//! Both operands must be integer types. Floats, booleans, strings,
//! pointers — all rejected with E0001 so codegen's `ops::bit`
//! (which assumes `into_int_value()`) can't crash on an ill-typed
//! operand. Already-errored subtrees (`Unit` / `Error`) pass
//! through without a duplicate diagnostic.

use super::super::super::ctx::LowerCtx;
use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::{BitOp, HirBitBinary, HirExpr, HirExprKind, HirType};

pub(crate) fn check(
    ctx: &mut LowerCtx,
    op: BitOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    if !is_integer_or_deferred(&lhs.ty) || !is_integer_or_deferred(&rhs.ty) {
        let lhs_p = ctx.pretty_type(&lhs.ty);
        let rhs_p = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::bitwise_non_integer(&lhs_p, &rhs_p, span));
    }
    // For shift ops with a literal count, reject counts >= the LHS
    // type width. LLVM's `shl/lshr/ashr` produce poison values when
    // the count is out of range, and a runtime guard would be too
    // expensive on every shift; literal-only check here covers the
    // common `1 << 32` programmer-error case without runtime cost.
    if matches!(op, BitOp::Shl | BitOp::Shr) {
        if let HirExprKind::IntLiteral(n) = rhs.kind {
            if let Some(width) = type_bit_width(&lhs.ty) {
                if n < 0 || (n as u64) >= u64::from(width) {
                    let ty_p = ctx.pretty_type(&lhs.ty);
                    ctx.err(SemanticError::shift_count_too_wide(n, width, &ty_p, span));
                }
            }
        }
    }
    let ty = lhs.ty.clone();
    ctx.make_expr(
        span,
        ty,
        HirExprKind::BitBinary(HirBitBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }),
    )
}

fn is_integer_or_deferred(ty: &HirType) -> bool {
    ty.is_integer() || matches!(ty, HirType::Unit | HirType::Error)
}

/// Bit width of an integer type, or `None` for non-integer / deferred
/// types (`Unit`, `Error`). Used by the shift-count-out-of-range check.
fn type_bit_width(ty: &HirType) -> Option<u32> {
    match ty {
        HirType::I8 => Some(8),
        HirType::I16 => Some(16),
        HirType::I32 => Some(32),
        HirType::I64 => Some(64),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::leaves::literals;
    use super::*;
    use axle_hir::HirType;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn and_preserves_i32() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::int_literal(&mut ctx, 0xff, sp());
        let rhs = literals::int_literal(&mut ctx, 0x0f, sp());
        let e = check(&mut ctx, BitOp::And, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::I32);
        assert!(matches!(
            e.kind,
            HirExprKind::BitBinary(HirBitBinary { op: BitOp::And, .. })
        ));
    }
}
