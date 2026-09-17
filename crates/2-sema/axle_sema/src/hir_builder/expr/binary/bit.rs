//! Bitwise / shift operators: `& | ^ << >> >>>`.
//!
//! Both operands must be integer types, or integer-lane vectors under the rule
//! in [`super::bit_vector`]. Floats, booleans, strings, pointers — all rejected
//! with E0001 so codegen's `ops::bit` (which assumes an integer or an
//! integer-lane vector) can't crash on an ill-typed operand. Already-errored
//! subtrees (`Unit` / `Error`) pass through without a duplicate diagnostic.

use axle_diagnostics::Span;
use axle_hir::{BitOp, HirBitBinary, HirExpr, HirExprKind, HirType, ScalarSignedness};

use super::bit_vector::{self, VectorBitOperands};
use super::shift_count;
use crate::assignability::{join_numeric, NumericJoin};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

pub(crate) fn check(
    ctx: &mut LowerCtx,
    op: BitOp,
    mut lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    // The count a shift shifts by is that count confined to the shifted
    // width, and it is confined before the shape rule so the one scalar mask
    // also serves the count a vector shift broadcasts.
    let rhs = if op.is_shift() {
        shift_count::confine(ctx, &lhs.ty, rhs, span)
    } else {
        rhs
    };
    // A vector result takes the left operand's shape: no promotion joins two
    // vectors, and a shift count never widens what it shifts.
    let mut rhs = match bit_vector::check_operands(ctx, op, &lhs.ty, rhs, span) {
        VectorBitOperands::Scalar(rhs) => rhs,
        VectorBitOperands::Accepted(rhs) => {
            let ty = lhs.ty.clone();
            return build(ctx, op, ty, lhs, rhs, span);
        }
        VectorBitOperands::Rejected(rhs) => return build(ctx, op, HirType::Error, lhs, rhs, span),
    };
    // The shift count keeps its own type — `x << n` does not join, so a
    // literal count has no counterpart to adopt from.
    if matches!(op, BitOp::And | BitOp::Or | BitOp::Xor) {
        super::adopt_unsigned_literal_type(&mut lhs, &mut rhs);
    }
    if !(lhs.ty.is_integer() || lhs.ty.is_deferred())
        || !(rhs.ty.is_integer() || rhs.ty.is_deferred())
    {
        let lhs_p = ctx.pretty_type(&lhs.ty);
        let rhs_p = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::bitwise_non_integer(&lhs_p, &rhs_p, span));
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
    build(ctx, op, ty, lhs, rhs, span)
}

pub(super) fn build(
    ctx: &mut LowerCtx,
    op: BitOp,
    ty: HirType,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    ctx.make_expr(
        span,
        ty,
        HirExprKind::BitBinary(HirBitBinary {
            // Refreshed by `hir_analyses::scalar_signedness` after every
            // transform; the default here is what an un-analysed tree means.
            signedness: ScalarSignedness::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }),
    )
}

#[cfg(test)]
mod tests {
    use axle_hir::{HirNodeId, HirType};

    use super::*;
    use crate::error::ErrorCode;
    use crate::hir_builder::expr::leaves::literals;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn typed_int(ty: HirType, v: i128) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, HirExprKind::IntLiteral(v))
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
            HirNodeId::new(0),
            sp(),
            HirType::F64,
            HirExprKind::FloatLiteral(1.0),
        );
        let rhs = literals::int_literal(&mut ctx, 1, sp());
        let _ = check(&mut ctx, BitOp::And, lhs, rhs, sp());
        let codes: Vec<_> = ctx.errors.iter().map(|e| e.code).collect();
        assert!(
            codes.contains(&ErrorCode::E0001),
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

    fn vector(elem: HirType, lanes: u32) -> HirType {
        HirType::Vec {
            elem: Box::new(elem),
            lanes,
        }
    }

    fn local(ty: HirType, id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Local(axle_hir::LocalId::new(id)),
        )
    }

    fn codes(ctx: &LowerCtx) -> Vec<ErrorCode> {
        ctx.errors.iter().map(|e| e.code).collect()
    }

    /// Two vectors of one integer-lane shape combine lane-wise, and the result
    /// is that shape — the same verdict vector arithmetic reaches.
    #[test]
    fn test_bit_and_two_i32x8_vectors_keeps_the_vector_type() {
        let mut ctx = LowerCtx::new();
        let ty = vector(HirType::I32, 8);
        let e = check(
            &mut ctx,
            BitOp::And,
            local(ty.clone(), 1),
            local(ty.clone(), 2),
            sp(),
        );
        assert!(ctx.errors.is_empty(), "got {:?}", ctx.errors);
        assert_eq!(e.ty, ty);
    }

    /// A scalar shift count on a vector is broadcast by sema into a `Splat` of
    /// the shifted shape, after the literal adopts the lane type — so codegen
    /// only ever sees two operands of one vector type.
    #[test]
    fn test_bit_shr_scalar_literal_count_on_u32x16_becomes_a_splat_of_the_lane_type() {
        use axle_hir::{HirCallTarget, VectorElem, VectorOp, VectorShape};

        let mut ctx = LowerCtx::new();
        let ty = vector(HirType::U32, 16);
        let count = literals::int_literal(&mut ctx, 3, sp());
        let e = check(&mut ctx, BitOp::Shr, local(ty.clone(), 1), count, sp());
        assert!(ctx.errors.is_empty(), "got {:?}", ctx.errors);
        assert_eq!(e.ty, ty);
        let HirExprKind::BitBinary(b) = &e.kind else {
            panic!("expected BitBinary, got {:?}", e.kind);
        };
        let HirExprKind::Call(call) = &b.rhs.kind else {
            panic!("the count must be broadcast, got {:?}", b.rhs.kind);
        };
        assert!(matches!(
            call.target,
            HirCallTarget::VectorBuiltin {
                shape: VectorShape {
                    elem: VectorElem::U32,
                    lanes: 16
                },
                op: VectorOp::Splat,
            }
        ));
        assert_eq!(b.rhs.ty, ty);
        assert_eq!(call.args[0].ty, HirType::U32);
        assert!(ctx.program.uses_simd);
    }

    /// A float lane has no bits to `&`.
    #[test]
    fn test_bit_and_float_lane_vectors_emits_e0001() {
        let mut ctx = LowerCtx::new();
        let ty = vector(HirType::F32, 8);
        let _ = check(
            &mut ctx,
            BitOp::And,
            local(ty.clone(), 1),
            local(ty, 2),
            sp(),
        );
        assert_eq!(codes(&ctx), vec![ErrorCode::E0001]);
    }

    /// Signed and unsigned lanes are distinct shapes: combining them would pick
    /// one reading of the other's bits.
    #[test]
    fn test_bit_and_signed_with_unsigned_lanes_emits_e0001() {
        let mut ctx = LowerCtx::new();
        let _ = check(
            &mut ctx,
            BitOp::And,
            local(vector(HirType::I32, 8), 1),
            local(vector(HirType::U32, 8), 2),
            sp(),
        );
        assert_eq!(codes(&ctx), vec![ErrorCode::E0001]);
    }

    #[test]
    fn test_bit_and_different_lane_counts_emits_e0001() {
        let mut ctx = LowerCtx::new();
        let _ = check(
            &mut ctx,
            BitOp::And,
            local(vector(HirType::I32, 8), 1),
            local(vector(HirType::I32, 4), 2),
            sp(),
        );
        assert_eq!(codes(&ctx), vec![ErrorCode::E0001]);
    }

    /// Only a shift count is broadcast; `v & 1` is the implicit broadcasting
    /// vector arithmetic refuses.
    #[test]
    fn test_bit_and_vector_with_scalar_emits_e0001() {
        let mut ctx = LowerCtx::new();
        let one = literals::int_literal(&mut ctx, 1, sp());
        let _ = check(
            &mut ctx,
            BitOp::And,
            local(vector(HirType::I32, 8), 1),
            one,
            sp(),
        );
        assert_eq!(codes(&ctx), vec![ErrorCode::E0001]);
    }

    #[test]
    fn test_bit_scalar_shifted_by_a_vector_emits_e0001() {
        let mut ctx = LowerCtx::new();
        let _ = check(
            &mut ctx,
            BitOp::Shl,
            typed_int(HirType::I32, 1),
            local(vector(HirType::I32, 8), 1),
            sp(),
        );
        assert_eq!(codes(&ctx), vec![ErrorCode::E0001]);
    }

    /// The literal range check applies per lane width, before the literal is
    /// broadcast: `i32x8 << 32` is poison on every lane.
    #[test]
    fn test_bit_shl_literal_count_at_lane_width_emits_shift_count_diagnostic() {
        let mut ctx = LowerCtx::new();
        let count = literals::int_literal(&mut ctx, 32, sp());
        let _ = check(
            &mut ctx,
            BitOp::Shl,
            local(vector(HirType::I32, 8), 1),
            count,
            sp(),
        );
        assert_eq!(codes(&ctx), vec![ErrorCode::E0001]);
        assert!(
            format!("{:?}", ctx.errors).contains("Shift count 32"),
            "got {:?}",
            ctx.errors
        );
    }

    /// A non-literal count is applied to every lane, so it must already be the
    /// lane type — an `i32` count on `u32` lanes is the signedness mix a lane
    /// argument refuses everywhere else.
    #[test]
    fn test_bit_shr_count_of_another_scalar_type_emits_e0001() {
        let mut ctx = LowerCtx::new();
        let _ = check(
            &mut ctx,
            BitOp::Shr,
            local(vector(HirType::U32, 16), 1),
            local(HirType::I32, 2),
            sp(),
        );
        assert_eq!(codes(&ctx), vec![ErrorCode::E0001]);
        assert!(
            format!("{:?}", ctx.errors).contains("Shift count for u32x16"),
            "got {:?}",
            ctx.errors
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
