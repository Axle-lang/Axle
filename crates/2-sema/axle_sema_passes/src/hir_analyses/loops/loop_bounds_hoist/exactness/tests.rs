//! Each no-overflow verdict against the sign argument that licenses it, and each
//! refusal against the wrap that would make the claim false.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ops::{ArithOp, CastKind};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirArithBinary, HirArrayLen, HirCastExpr, HirExpr, HirExprKind};

use super::mark_exact;

const NONNEG: LocalId = LocalId::new(1);
const UNKNOWN: LocalId = LocalId::new(2);

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::FIRST, Span::dummy(), ty, kind)
}

fn local(id: LocalId) -> HirExpr {
    expr(HirType::I32, HirExprKind::Local(id))
}

fn lit(v: i128) -> HirExpr {
    expr(HirType::I32, HirExprKind::IntLiteral(v))
}

fn arith_of(ty: HirType, op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    expr(
        ty.clone(),
        HirExprKind::ArithBinary(HirArithBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: ty,
            signedness: Default::default(),
            div: Default::default(),
            exactness: Default::default(),
        }),
    )
}

fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    arith_of(HirType::I32, op, lhs, rhs)
}

fn widen(inner: HirExpr, to: HirType) -> HirExpr {
    expr(
        to.clone(),
        HirExprKind::Cast(HirCastExpr {
            expr: Box::new(inner),
            to,
            kind: CastKind::IntWidening,
            narrowing_fit: Default::default(),
            signedness: Default::default(),
        }),
    )
}

/// Whether `mark_exact` proves `idx`'s root never leaves its window, `nonneg`
/// holding `NONNEG`.
fn proven(mut idx: HirExpr) -> bool {
    let nonneg: HashSet<LocalId> = [NONNEG].into();
    mark_exact(&mut idx, &nonneg);
    let mut node = &idx;
    while let HirExprKind::Cast(c) = &node.kind {
        node = &c.expr;
    }
    match &node.kind {
        HirExprKind::ArithBinary(b) => b.exactness.is_proven_exact(),
        other => panic!("the fixture's root is an arithmetic node, got {other:?}"),
    }
}

/// `cursor + 1`: the literal is `≥ 0`, so a signed overflow would have wrapped
/// below zero. The cursor's sign is unknown, so for an unsigned window
/// `cursor + 1` can still wrap to zero.
#[test]
fn test_exactness_add_of_a_nonneg_literal_is_proven_signed_only() {
    assert!(proven(arith(ArithOp::Add, local(UNKNOWN), lit(1))));
    assert!(proven(arith(ArithOp::Add, lit(1), local(UNKNOWN))));
    let unsigned = arith_of(
        HirType::U32,
        ArithOp::Add,
        expr(HirType::U32, HirExprKind::Local(UNKNOWN)),
        expr(HirType::U32, HirExprKind::IntLiteral(1)),
    );
    assert!(!proven(unsigned));
}

/// `i + d` with `d` of unknown sign: with neither sign known, even the signed
/// argument can be wrong (`-100 + -100` is `56` in 8 bits).
#[test]
fn test_exactness_add_of_two_unknown_signs_claims_nothing() {
    assert!(!proven(arith(ArithOp::Add, local(UNKNOWN), local(UNKNOWN))));
    assert!(!proven(arith(ArithOp::Add, local(UNKNOWN), lit(-1))));
}

/// Two signed operands `≥ 0` with a result `≥ 0`: in the window both ways.
#[test]
fn test_exactness_add_of_two_nonneg_signed_operands_is_proven() {
    assert!(proven(arith(ArithOp::Add, local(NONNEG), lit(3))));
}

/// An unsigned sum is never proven, whatever the operand signs: the precheck's
/// argument is modular, so `254 + 3` wraps to `1` in 8 bits, lands in the covered
/// range, and a no-wrap flag on that sum would be poison.
#[test]
fn test_exactness_unsigned_operation_is_never_proven() {
    for op in [ArithOp::Add, ArithOp::Sub] {
        let unsigned = arith_of(
            HirType::U8,
            op,
            expr(HirType::U8, HirExprKind::Local(NONNEG)),
            expr(HirType::U8, HirExprKind::IntLiteral(3)),
        );
        assert!(
            !proven(unsigned),
            "{op:?} over non-negative unsigned operands"
        );
    }
}

/// `x - c` with `x` of unknown sign: `-120 - 20` wraps to `116` in 8 bits, an
/// in-range index formed through an overflow.
#[test]
fn test_exactness_sub_from_an_unknown_sign_claims_nothing() {
    assert!(!proven(arith(ArithOp::Sub, local(UNKNOWN), lit(20))));
}

/// `x - y` with `x ≥ 0`: only a negative `y` could push it past the top, and
/// that wraps below zero. With `y ≥ 0` too, `x ≥ y` and an unsigned difference
/// is exact as well.
#[test]
fn test_exactness_sub_follows_the_sign_of_each_operand() {
    assert!(proven(arith(ArithOp::Sub, local(NONNEG), local(UNKNOWN))));
    assert!(proven(arith(ArithOp::Sub, local(NONNEG), lit(1))));
}

/// A product wraps onto any value, non-negative operands included (`100 · 3`
/// is `44` in 8 bits): no claim, whatever the signs.
#[test]
fn test_exactness_mul_claims_nothing_even_on_nonneg_operands() {
    assert!(!proven(arith(ArithOp::Mul, local(NONNEG), lit(3))));
}

/// The root seen through a widening that keeps its value; a value widened
/// from an unsigned type is `≥ 0`, and an array length always is.
#[test]
fn test_exactness_reads_through_widenings_and_unsigned_sources() {
    let byte = expr(HirType::U8, HirExprKind::Local(UNKNOWN));
    assert!(proven(widen(
        arith(ArithOp::Add, widen(byte, HirType::I32), lit(2)),
        HirType::I64
    )));
    let len = expr(
        HirType::I32,
        HirExprKind::ArrayLen(HirArrayLen {
            receiver: Box::new(local(UNKNOWN)),
            len_source: Default::default(),
        }),
    );
    assert!(proven(arith(ArithOp::Sub, len, lit(1))));
}
