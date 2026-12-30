//! Unit tests of the `infer` module.

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ops::ArithOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::expr::{Binding, HirArithBinary};

use super::*;

fn lit(v: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(v),
    )
}

#[test]
fn literal_yields_exact() {
    let s = BoundsScope::new();
    assert_eq!(infer_range(&lit(7), &s), IntRange::exact(7));
}

#[test]
fn local_uses_scope_lookup() {
    let mut s = BoundsScope::new();
    s.bind_place(Binding::Local(LocalId::new(3)), IntRange::from_range(0, 10));
    let local = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Local(LocalId::new(3)),
    );
    assert_eq!(infer_range(&local, &s), IntRange::from_range(0, 10));
}

#[test]
fn add_propagates_bounds() {
    let s = BoundsScope::new();
    let lhs = lit(2);
    let rhs = lit(3);
    let add = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            exactness: Default::default(),
        }),
    );
    // 2 + 3 = exact 5 → [5, 6[
    assert_eq!(infer_range(&add, &s), IntRange::exact(5));
}

#[test]
fn and_with_constant_mask_bounds_unknown_operand() {
    use axle_hir_core::ops::BitOp;

    use axle_hir::expr::HirBitBinary;

    let s = BoundsScope::new();
    // `x & 7` where `x` is an unbound local — provably `[0, 8)`
    // regardless of `x`, since masking by a non-negative constant
    // clears the high bits.
    let x = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Local(LocalId::new(42)),
    );
    let masked = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::BitBinary(HirBitBinary {
            signedness: Default::default(),
            op: BitOp::And,
            lhs: Box::new(x),
            rhs: Box::new(lit(7)),
        }),
    );
    assert_eq!(infer_range(&masked, &s), IntRange::from_range(0, 8));
}

/// A contradictory constraint set (`i >= 64 && i < 10`) pins the shift count
/// to the **empty** half-open range `[64, 64)`, i.e. ⊥ — the program point is
/// unreachable.
///
/// The answer must be "unknown", and not because of a panic guard. A bound
/// derived from ⊥ is vacuously true and is a claim about *reachability*, not
/// about a value; the previous arm turned it into `[0, 1)` — "this shift is
/// exactly zero" — by shifting an endpoint past the type width and reading the
/// `checked_shr` failure as a zero. `nonneg_facts` refuses ⊥ for the same
/// reason on the analysis side, and the kernel refuses it here.
#[test]
fn shift_by_an_empty_count_range_is_unknown() {
    use axle_hir_core::ops::BitOp;

    use axle_hir::expr::HirBitBinary;

    let mut s = BoundsScope::new();
    s.bind_place(
        Binding::Local(LocalId::new(7)),
        IntRange::from_range(64, 64),
    );
    let count = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Local(LocalId::new(7)),
    );
    let shifted = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::BitBinary(HirBitBinary {
            signedness: Default::default(),
            op: BitOp::Shr,
            lhs: Box::new(lit(100)),
            rhs: Box::new(count),
        }),
    );
    assert_eq!(infer_range(&shifted, &s), IntRange::unknown());
}

#[test]
fn test_neg_of_i64_min_literal_yields_unknown() {
    use axle_hir::expr::HirUnaryExpr;
    // `-(i64::MIN)` is not representable; the Neg fold must degrade
    // to `unknown` rather than overflow on the `checked_neg` step.
    let s = BoundsScope::new();
    let neg = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::Unary(HirUnaryExpr {
            op: UnaryOp::Neg,
            operand: Box::new(lit(i128::from(i64::MIN))),
            exactness: Default::default(),
        }),
    );
    assert_eq!(infer_range(&neg, &s), IntRange::unknown());
}

#[test]
fn test_add_at_i64_max_yields_unknown() {
    // `[i64::MAX, ?) + [1, ?)` overflows the upper-bound addition, so the
    // arm must bail to `unknown` rather than wrap. The `exact(i64::MAX)`
    // lhs has `hi == None`, so `both_bounded` short-circuits — the test
    // asserts the safe degradation either way.
    let s = BoundsScope::new();
    let add = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(lit(i128::from(i64::MAX))),
            rhs: Box::new(lit(1)),
            unified_ty: HirType::I64,
            exactness: Default::default(),
        }),
    );
    assert_eq!(infer_range(&add, &s), IntRange::unknown());
}

/// A shift whose result cannot be represented degrades to "unknown", which
/// is what keeps the check. `2^62 << 4` is `2^66`: the previous i64 arm had
/// to reconstruct the value and test the round trip to notice, because
/// `checked_shl` truncates rather than failing. In the kernel's `i128`
/// endpoints the product is exact and simply falls outside the result type's
/// window, so the confinement answers ⊤ and no arm has to detect anything.
#[test]
fn test_shl_beyond_the_result_type_yields_unknown() {
    use axle_hir_core::ops::BitOp;

    let mut s = BoundsScope::new();
    let big = 1i64 << 62;
    let l = ranged_local(&mut s, 1, IntRange::from_range(0, i128::from(big) + 1));
    let e = bit(BitOp::Shl, l, lit(4));
    assert_eq!(infer_range(&e, &s), IntRange::unknown());
}

/// The other side of that frontier: a shift that fits propagates exactly.
/// `[0, 8] << 2` is `[0, 32]`, i.e. `[0, 33)` half-open.
#[test]
fn test_shl_within_the_result_type_propagates() {
    use axle_hir_core::ops::BitOp;

    let mut s = BoundsScope::new();
    let l = ranged_local(&mut s, 1, IntRange::from_range(0, 9));
    let e = bit(BitOp::Shl, l, lit(2));
    assert_eq!(infer_range(&e, &s), IntRange::from_range(0, 33));
}

/// A `BitBinary` node of `i64` result type — wide enough that the wrap
/// confinement is not what the bit tests are measuring.
fn bit(op: axle_hir_core::ops::BitOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::BitBinary(axle_hir::expr::HirBitBinary {
            signedness: Default::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }),
    )
}

/// A local of `i64` type bound to `range` in a fresh scope, plus the node
/// that reads it — the shape the bit tests need to hand a *range* rather
/// than a literal to an operand.
fn ranged_local(s: &mut BoundsScope, id: u32, range: IntRange) -> HirExpr {
    s.bind_place(Binding::Local(LocalId::new(id)), range);
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::Local(LocalId::new(id)),
    )
}

fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            exactness: Default::default(),
        }),
    )
}

#[test]
fn test_apply_arith_sub_propagates_bounds() {
    // `[10, 10] - [1, 1]` = exact 9.
    let s = BoundsScope::new();
    let e = arith(ArithOp::Sub, lit(10), lit(1));
    assert_eq!(infer_range(&e, &s), IntRange::exact(9));
}

#[test]
fn test_apply_arith_mul_propagates_bounds_on_nonneg_operands() {
    // `[3, 3] * [4, 4]` = exact 12.
    let s = BoundsScope::new();
    let e = arith(ArithOp::Mul, lit(3), lit(4));
    assert_eq!(infer_range(&e, &s), IntRange::exact(12));
}

/// A mixed-sign product is exact, not unknown. The previous arm required both
/// operands non-negative and punted otherwise — "mixed signs would require
/// min/max over the four corner products", which is precisely what
/// `Interval::mul` does.
#[test]
fn test_mul_of_mixed_signs_takes_the_corner_products() {
    let s = BoundsScope::new();
    let e = arith(ArithOp::Mul, lit(-3), lit(4));
    assert_eq!(infer_range(&e, &s), IntRange::exact(-12));
}

#[test]
fn test_apply_arith_div_propagates_bounds_on_nonneg_operands() {
    // `[10, 10] / [2, 2]` = exact 5.
    let s = BoundsScope::new();
    let e = arith(ArithOp::Div, lit(10), lit(2));
    assert_eq!(infer_range(&e, &s), IntRange::exact(5));
}

/// A divisor range that *touches* zero still bounds the quotient: dividing by
/// zero traps, so no value it would have produced is in the result set, and
/// the surviving values all divided by something in `[1, 2]`. The previous arm
/// rejected the whole range on the `rlo > 0` guard.
#[test]
fn test_div_by_a_range_touching_zero_peels_the_trap() {
    let mut s = BoundsScope::new();
    s.bind_place(Binding::Local(LocalId::new(1)), IntRange::from_range(0, 3));
    let divisor = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Local(LocalId::new(1)),
    );
    let e = arith(ArithOp::Div, lit(10), divisor);
    assert_eq!(infer_range(&e, &s), IntRange::from_range(5, 11));
}

/// `n % 5` on a non-negative `n` lands in `[0, 4]`, i.e. `[0, 5)` half-open.
/// The previous arm bounded it by the divisor range's *exclusive* upper, one
/// too wide, because it read the half-open representation as a value.
#[test]
fn test_mod_is_bounded_by_the_modulus_minus_one() {
    let s = BoundsScope::new();
    let e = arith(ArithOp::Mod, lit(17), lit(5));
    assert_eq!(infer_range(&e, &s), IntRange::from_range(0, 5));
}

/// `[0, 3] | [0, 7]` sets no bit above the top bit of `3 | 7`, so the bound
/// is `[0, 7]` — `[0, 8)` half-open. Bounding the result by twice the larger
/// maximum is sound but twice as wide (`[0, 16)`); the kernel's all-ones
/// cover is tighter.
#[test]
fn test_or_is_bounded_by_the_all_ones_cover() {
    use axle_hir_core::ops::BitOp;

    let mut s = BoundsScope::new();
    let l = ranged_local(&mut s, 1, IntRange::from_range(0, 4));
    let r = ranged_local(&mut s, 2, IntRange::from_range(0, 8));
    let e = bit(BitOp::Or, l, r);
    assert_eq!(infer_range(&e, &s), IntRange::from_range(0, 8));
}

#[test]
fn test_xor_is_bounded_by_the_all_ones_cover() {
    use axle_hir_core::ops::BitOp;

    let mut s = BoundsScope::new();
    let l = ranged_local(&mut s, 1, IntRange::from_range(0, 4));
    let r = ranged_local(&mut s, 2, IntRange::from_range(0, 8));
    let e = bit(BitOp::Xor, l, r);
    assert_eq!(infer_range(&e, &s), IntRange::from_range(0, 8));
}

/// An AND is bounded by whichever operand is provably non-negative, and the
/// *other* one being negative does not spoil it: masking by `[0, 7]` clears
/// every bit above bit 2 whatever it is applied to. The hand-written arm
/// required **both** operands non-negative unless one was a literal, so this
/// pair answered "unknown" — a conservatism, not a requirement, and the one
/// that made `arr[i & mask]` depend on how `mask` was spelled.
#[test]
fn test_and_is_bounded_by_the_nonneg_operand_alone() {
    use axle_hir_core::ops::BitOp;

    let mut s = BoundsScope::new();
    let l = ranged_local(&mut s, 1, IntRange::from_range(-4, 4));
    let r = ranged_local(&mut s, 2, IntRange::from_range(0, 8));
    let e = bit(BitOp::And, l, r);
    assert_eq!(infer_range(&e, &s), IntRange::from_range(0, 8));
}

#[test]
fn unknown_lhs_taints_result() {
    let mut s = BoundsScope::new();
    // Local with no recorded range.
    let local = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Local(LocalId::new(99)),
    );
    let add = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(local),
            rhs: Box::new(lit(1)),
            unified_ty: HirType::I32,
            exactness: Default::default(),
        }),
    );
    assert_eq!(infer_range(&add, &s), IntRange::unknown());
    // Sanity: silence unused-mut.
    s.bind_place(Binding::Local(LocalId::new(0)), IntRange::exact(0));
}
