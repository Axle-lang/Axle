//! Each overflow claim against the sign argument that licenses it, and each
//! refusal against the wrap that would make the claim false.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir::{
    ArithExactness, ArithOp, CastKind, HirArithBinary, HirArrayLen, HirCastExpr, HirExpr,
    HirExprKind, HirNodeId, HirType, LocalId,
};

use super::mark_exact;

const NONNEG: LocalId = LocalId(1);
const UNKNOWN: LocalId = LocalId(2);

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::FIRST, Span::dummy(), ty, kind)
}

fn local(id: LocalId) -> HirExpr {
    expr(HirType::I32, HirExprKind::Local(id))
}

fn lit(v: i128) -> HirExpr {
    expr(HirType::I32, HirExprKind::IntLiteral(v))
}

fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    expr(
        HirType::I32,
        HirExprKind::ArithBinary(HirArithBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            signedness: Default::default(),
            div: Default::default(),
            exactness: Default::default(),
        }),
    )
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

/// The claim `mark_exact` stamps on `idx`'s root, `nonneg` holding `NONNEG`.
fn claim(mut idx: HirExpr) -> ArithExactness {
    let nonneg: HashSet<LocalId> = [NONNEG].into();
    mark_exact(&mut idx, &nonneg);
    let mut node = &idx;
    while let HirExprKind::Cast(c) = &node.kind {
        node = &c.expr;
    }
    match &node.kind {
        HirExprKind::ArithBinary(b) => b.exactness,
        other => panic!("the fixture's root is an arithmetic node, got {other:?}"),
    }
}

/// `cursor + 1`: the literal is `≥ 0`, so a signed overflow would have wrapped
/// below zero — `nsw`. The cursor's sign is unknown, so `cursor + 1 < 1` is
/// possible and `nuw` is not.
#[test]
fn test_exactness_add_of_a_nonneg_literal_is_signed_exact_only() {
    assert_eq!(
        claim(arith(ArithOp::Add, local(UNKNOWN), lit(1))),
        ArithExactness::NoSignedWrap
    );
    assert_eq!(
        claim(arith(ArithOp::Add, lit(1), local(UNKNOWN))),
        ArithExactness::NoSignedWrap
    );
}

/// `i + d` with `d` of unknown sign: `i + (-1)` is `i + 0xFFFF_FFFF` unsigned,
/// so `nuw` would be poison — and with neither sign known, even `nsw` can be
/// wrong (`-100 + -100` is `56` in 8 bits).
#[test]
fn test_exactness_add_of_two_unknown_signs_claims_nothing() {
    assert_eq!(
        claim(arith(ArithOp::Add, local(UNKNOWN), local(UNKNOWN))),
        ArithExactness::Wrapping
    );
    assert_eq!(
        claim(arith(ArithOp::Add, local(UNKNOWN), lit(-1))),
        ArithExactness::Wrapping
    );
}

/// Two operands `≥ 0` with a result `≥ 0`: exact both ways.
#[test]
fn test_exactness_add_of_two_nonneg_operands_is_exact() {
    assert_eq!(
        claim(arith(ArithOp::Add, local(NONNEG), lit(3))),
        ArithExactness::NoWrap
    );
}

/// `x - c` with `x` of unknown sign: `-120 - 20` wraps to `116` in 8 bits, an
/// in-range index formed through an overflow.
#[test]
fn test_exactness_sub_from_an_unknown_sign_claims_nothing() {
    assert_eq!(
        claim(arith(ArithOp::Sub, local(UNKNOWN), lit(20))),
        ArithExactness::Wrapping
    );
}

/// `x - y` with `x ≥ 0`: only a negative `y` could push it past the top, and
/// that wraps below zero — `nsw`. With `y ≥ 0` too, `x ≥ y`: `nuw`.
#[test]
fn test_exactness_sub_follows_the_sign_of_each_operand() {
    assert_eq!(
        claim(arith(ArithOp::Sub, local(NONNEG), local(UNKNOWN))),
        ArithExactness::NoSignedWrap
    );
    assert_eq!(
        claim(arith(ArithOp::Sub, local(NONNEG), lit(1))),
        ArithExactness::NoWrap
    );
}

/// A product wraps onto any value, non-negative operands included (`100 · 3`
/// is `44` in 8 bits): no claim, whatever the signs.
#[test]
fn test_exactness_mul_claims_nothing_even_on_nonneg_operands() {
    assert_eq!(
        claim(arith(ArithOp::Mul, local(NONNEG), lit(3))),
        ArithExactness::Wrapping
    );
}

/// The root seen through a widening that keeps its value; a value widened
/// from an unsigned type is `≥ 0`, and an array length always is.
#[test]
fn test_exactness_reads_through_widenings_and_unsigned_sources() {
    let byte = expr(HirType::U8, HirExprKind::Local(UNKNOWN));
    assert_eq!(
        claim(widen(
            arith(ArithOp::Add, widen(byte, HirType::I32), lit(2)),
            HirType::I64
        )),
        ArithExactness::NoWrap
    );
    let len = expr(
        HirType::I32,
        HirExprKind::ArrayLen(HirArrayLen {
            receiver: Box::new(local(UNKNOWN)),
            len_source: Default::default(),
        }),
    );
    assert_eq!(
        claim(arith(ArithOp::Sub, len, lit(1))),
        ArithExactness::NoWrap
    );
}
