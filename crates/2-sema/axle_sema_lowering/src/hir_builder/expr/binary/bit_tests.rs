//! Unit tests of the `bit` module.

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ty::HirType;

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
        HirExprKind::Local(axle_hir_core::ids::LocalId::new(id)),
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
    use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};

    use axle_hir::expr::HirCallTarget;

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
        format!("{:?}", ctx.errors).contains("Shift count for `u32x16`"),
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

const SHIFT_COUNT: i128 = 3;
const COUNT_PAST_I8_WIDTH: i128 = 9;

/// `u8 << 3`: the count is read in the shifted type, so a vector shift of
/// `u8` lanes meets a count of its own lane and not an `i32`.
#[test]
fn test_bit_shift_literal_count_takes_the_shifted_type() {
    for ty in [HirType::I8, HirType::U8, HirType::U32, HirType::I64] {
        let mut ctx = LowerCtx::new();
        let lhs = typed_int(ty.clone(), 1);
        let rhs = typed_int(HirType::I32, SHIFT_COUNT);
        let e = check(&mut ctx, BitOp::Shl, lhs, rhs, sp());
        let HirExprKind::BitBinary(b) = e.kind else {
            panic!("expected BitBinary");
        };
        assert_eq!(b.rhs.ty, ty);
        assert!(ctx.errors.is_empty(), "{:?}", ctx.errors);
    }
}

/// A count past the width stays the diagnostic it is, and is not retyped to
/// hide it.
#[test]
fn test_bit_shift_literal_count_past_the_width_still_errors() {
    let mut ctx = LowerCtx::new();
    let lhs = typed_int(HirType::I8, 1);
    let rhs = typed_int(HirType::I32, COUNT_PAST_I8_WIDTH);
    let _ = check(&mut ctx, BitOp::Shl, lhs, rhs, sp());
    assert_eq!(ctx.errors.len(), 1, "{:?}", ctx.errors);
}

/// A count that is not a literal keeps its own type: only a literal adopts.
#[test]
fn test_bit_shift_non_literal_count_keeps_its_type() {
    let mut ctx = LowerCtx::new();
    let lhs = typed_int(HirType::U32, 1);
    let count = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::Local(axle_hir_core::ids::LocalId::new(0)),
    );
    let e = check(&mut ctx, BitOp::Shl, lhs, count, sp());
    let HirExprKind::BitBinary(b) = e.kind else {
        panic!("expected BitBinary");
    };
    assert_eq!(b.rhs.ty, HirType::I64);
}
