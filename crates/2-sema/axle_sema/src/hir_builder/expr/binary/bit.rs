//! Bitwise / shift operators: `& | ^ << >> >>>`.
//!
//! Both operands must be integer types. Floats, booleans, strings,
//! pointers — all rejected with E0001 so codegen's `ops::bit`
//! (which assumes `into_int_value()`) can't crash on an ill-typed
//! operand. Already-errored subtrees (`Unit` / `Error`) pass
//! through without a duplicate diagnostic.

use crate::assignability::{join_numeric, NumericJoin};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::{BitOp, HirBitBinary, HirExpr, HirExprKind, HirType};

pub(crate) fn check(
    ctx: &mut LowerCtx,
    op: BitOp,
    mut lhs: HirExpr,
    mut rhs: HirExpr,
    span: Span,
) -> HirExpr {
    // The shift count keeps its own type — `x << n` does not join, so a
    // literal count has no counterpart to adopt from.
    if matches!(op, BitOp::And | BitOp::Or | BitOp::Xor) {
        super::adopt_unsigned_literal_type(&mut lhs, &mut rhs);
    }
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
    if matches!(op, BitOp::Shl | BitOp::Shr | BitOp::Ushr) {
        if let HirExprKind::IntLiteral(n) = rhs.kind {
            if let Some(width) = lhs.ty.int_bit_width() {
                if n < 0 || (n as u64) >= u64::from(width) {
                    let ty_p = ctx.pretty_type(&lhs.ty);
                    ctx.err(SemanticError::shift_count_too_wide(n, width, &ty_p, span));
                }
            }
        }
    }
    // Result-type stamp must match what codegen produces. For
    // `& | ^` codegen widens the narrow operand to the wider type
    // (`reconcile_bitop_widths`), so the result type is the
    // promoted (wider) of the two — `i8 & i64` is `i64`. Stamping
    // `lhs.ty` here would make `expr.ty` lie about the runtime
    // width (CONV-001 drift). Shifts (`<< >>`) do NOT promote on
    // the count operand: `i32 << i64_count` stays `i32`, so the
    // result keeps `lhs.ty`.
    //
    // The shift count is exempt from the signedness rule for the same reason:
    // `x << n` does not join its operands, so `u32 << i32` invents no reading
    // of anything — exactly as `i32 << i64` is legal today.
    let ty = match op {
        BitOp::And | BitOp::Or | BitOp::Xor => match join_numeric(&lhs.ty, &rhs.ty) {
            NumericJoin::Ok(t) => t,
            NumericJoin::SignednessMismatch => {
                super::report_signedness_mix(ctx, &lhs.ty, &rhs.ty, span);
                HirType::Error
            }
            NumericJoin::NotNumeric => lhs.ty.clone(),
        },
        BitOp::Shl | BitOp::Shr | BitOp::Ushr => lhs.ty.clone(),
    };
    ctx.make_expr(
        span,
        ty,
        HirExprKind::BitBinary(HirBitBinary {
            // Refreshed by `hir_analyses::scalar_signedness` after every
            // transform; the default here is what an un-analysed tree means.
            signedness: axle_hir::ScalarSignedness::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }),
    )
}

fn is_integer_or_deferred(ty: &HirType) -> bool {
    ty.is_integer() || matches!(ty, HirType::Unit | HirType::Error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_builder::expr::leaves::literals;
    use axle_hir::HirType;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn typed_int(ty: HirType, v: i128) -> HirExpr {
        HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::IntLiteral(v),
        )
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

    /// `i8 & i64` widens to `i64` — the stamped result type must
    /// match the wider operand codegen extends both sides to,
    /// otherwise `expr.ty` lies about the runtime width.
    #[test]
    fn test_bit_and_mixed_width_widens_to_wider() {
        let mut ctx = LowerCtx::new();
        let lhs = typed_int(HirType::I8, 1);
        let rhs = typed_int(HirType::I64, 2);
        let e = check(&mut ctx, BitOp::And, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::I64);
    }

    /// A shift keeps the LHS type even when the count is a wider
    /// integer — `i32 << i64_count` is `i32`, not `i64`.
    #[test]
    fn test_bit_shl_keeps_lhs_type_on_wide_count() {
        let mut ctx = LowerCtx::new();
        let lhs = typed_int(HirType::I32, 1);
        let rhs = typed_int(HirType::I64, 3);
        let e = check(&mut ctx, BitOp::Shl, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::I32);
    }

    /// A float operand is not an integer — `f64 & 1` must emit
    /// E0001 (bitwise_non_integer).
    #[test]
    fn test_bit_and_float_operand_emits_e0001() {
        let mut ctx = LowerCtx::new();
        let lhs = HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::F64,
            HirExprKind::FloatLiteral(1.0),
        );
        let rhs = literals::int_literal(&mut ctx, 1, sp());
        let _ = check(&mut ctx, BitOp::And, lhs, rhs, sp());
        let codes: Vec<_> = ctx.errors.iter().map(|e| e.code).collect();
        assert!(
            codes.contains(&crate::error::ErrorCode::E0001),
            "expected E0001 for f64 & 1, got {:?}",
            codes
        );
    }

    /// A shift count `>=` the LHS width is poison in LLVM —
    /// `1_i32 << 32` must be caught at sema (shift_count_too_wide).
    #[test]
    fn test_bit_shl_count_at_width_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lhs = typed_int(HirType::I32, 1);
        let rhs = literals::int_literal(&mut ctx, 32, sp());
        let _ = check(&mut ctx, BitOp::Shl, lhs, rhs, sp());
        assert!(
            !ctx.errors.is_empty(),
            "1_i32 << 32 must emit a shift-count diagnostic"
        );
    }

    /// `>>>` types exactly like `>>`: integer LHS, result keeps the
    /// LHS type even with a wider count, and the same wide-count
    /// diagnostic applies.
    #[test]
    fn test_bit_ushr_keeps_lhs_type() {
        let mut ctx = LowerCtx::new();
        let lhs = typed_int(HirType::I64, 1);
        let rhs = typed_int(HirType::I32, 3);
        let e = check(&mut ctx, BitOp::Ushr, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::I64);
        assert!(matches!(
            e.kind,
            HirExprKind::BitBinary(HirBitBinary {
                op: BitOp::Ushr,
                ..
            })
        ));
    }

    /// A `>>>` count `>=` the LHS width is poison just like `>>`.
    #[test]
    fn test_bit_ushr_count_at_width_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lhs = typed_int(HirType::I32, 1);
        let rhs = literals::int_literal(&mut ctx, 32, sp());
        let _ = check(&mut ctx, BitOp::Ushr, lhs, rhs, sp());
        assert!(
            !ctx.errors.is_empty(),
            "1_i32 >>> 32 must emit a shift-count diagnostic"
        );
    }

    /// A negative literal shift count is also rejected.
    #[test]
    fn test_bit_shr_negative_count_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lhs = typed_int(HirType::I32, 1);
        let rhs = literals::int_literal(&mut ctx, -1, sp());
        let _ = check(&mut ctx, BitOp::Shr, lhs, rhs, sp());
        assert!(
            !ctx.errors.is_empty(),
            "1_i32 >> -1 must emit a shift-count diagnostic"
        );
    }
}
