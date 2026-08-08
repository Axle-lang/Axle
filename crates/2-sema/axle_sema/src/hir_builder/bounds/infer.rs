//! Range inference for HIR expressions.
//!
//! Walks an `HirExpr` and produces an `IntRange` describing every
//! value the expression can take at this program point. Conservative:
//! anything we can't statically reason about returns `unknown()`.
//!
//! Currently handles:
//! - `IntLiteral(v)` → `[v, v+1[`
//! - `Local(id)` → lookup in `BoundsScope`
//! - `ArithBinary(Add | Sub | Mul)` with known sub-ranges, propagated
//!   through `apply_arith`. Mul is only sound when both ranges are
//!   non-negative — mixed signs are punted to `unknown()`.

use super::BoundsScope;
use super::IntRange;
use axle_hir::{ArithOp, BitOp, HirExpr, HirExprKind, UnaryOp};

/// Infer a static range for `expr` against the current `scope`.
/// Returns `IntRange::unknown()` for anything we can't prove.
pub(crate) fn infer_range(expr: &HirExpr, scope: &BoundsScope) -> IntRange {
    match &expr.kind {
        HirExprKind::IntLiteral(v) => IntRange::exact(*v),
        HirExprKind::Local(id) => scope.range_of(*id).unwrap_or_else(IntRange::unknown),
        // Negative literals parse as `Unary(Neg, IntLiteral(n))` —
        // fold that here so `arr[-1]` can be flagged.
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::Neg) => {
            match infer_range(&u.operand, scope) {
                IntRange {
                    lo: Some(lo),
                    hi: Some(hi),
                } => {
                    // Negating `[lo, hi)` yields `[-(hi-1), -lo+1)`.
                    // Each signed op overflows at `i64::MIN`, so any
                    // step that can't be represented degrades the
                    // whole range to `unknown` rather than wrapping.
                    let new_lo = hi.checked_sub(1).and_then(i64::checked_neg);
                    let new_hi = lo.checked_neg().and_then(|x| x.checked_add(1));
                    match (new_lo, new_hi) {
                        (Some(lo), Some(hi)) => IntRange::from_range(lo, hi),
                        _ => IntRange::unknown(),
                    }
                }
                _ => IntRange::unknown(),
            }
        }
        HirExprKind::ArithBinary(ab) => {
            let l = infer_range(&ab.lhs, scope);
            let r = infer_range(&ab.rhs, scope);
            apply_arith(ab.op, &l, &r)
        }
        HirExprKind::BitBinary(bb) => {
            let l = infer_range(&bb.lhs, scope);
            let r = infer_range(&bb.rhs, scope);
            apply_bit(bb.op, &l, &r)
        }
        _ => IntRange::unknown(),
    }
}

/// Both ranges fully bounded as `(llo, lhi, rlo, rhi)`, or `None` when
/// either end is unknown — the shared precondition of the arithmetic
/// and bitwise combinators, which can't reason about a half-open range.
fn both_bounded(l: &IntRange, r: &IntRange) -> Option<(i64, i64, i64, i64)> {
    Some((l.lo?, l.hi?, r.lo?, r.hi?))
}

/// Combine two `IntRange` operands through an arithmetic op. Each
/// arm requires both ranges to be fully bounded — anything else
/// short-circuits to `unknown` rather than guessing.
fn apply_arith(op: ArithOp, l: &IntRange, r: &IntRange) -> IntRange {
    let Some((llo, lhi, rlo, rhi)) = both_bounded(l, r) else {
        return IntRange::unknown();
    };
    match op {
        // [a, b[ + [c, d[  =  [a+c, (b-1)+(d-1)+1[
        ArithOp::Add => {
            match (
                llo.checked_add(rlo),
                lhi.checked_add(rhi).and_then(|x| x.checked_sub(1)),
            ) {
                (Some(lo), Some(hi)) => IntRange::from_range(lo, hi),
                _ => IntRange::unknown(),
            }
        }
        // [a, b[ - [c, d[  =  [a-(d-1), (b-1)-c+1[  =  [a-d+1, b-c[
        ArithOp::Sub => {
            let Some(rhi_dec) = rhi.checked_sub(1) else {
                return IntRange::unknown();
            };
            match (llo.checked_sub(rhi_dec), lhi.checked_sub(rlo)) {
                (Some(lo), Some(hi)) => IntRange::from_range(lo, hi),
                _ => IntRange::unknown(),
            }
        }
        // Multiplication is only monotonic on non-negative ranges.
        // Mixed signs would require min/max over the four corner
        // products; punt to `unknown` until a real use case lands.
        ArithOp::Mul if llo >= 0 && rlo >= 0 => {
            let (Some(lhi_dec), Some(rhi_dec)) = (lhi.checked_sub(1), rhi.checked_sub(1)) else {
                return IntRange::unknown();
            };
            match (llo.checked_mul(rlo), lhi_dec.checked_mul(rhi_dec)) {
                (Some(lo), Some(hi)) => IntRange::from_range(lo, hi + 1),
                _ => IntRange::unknown(),
            }
        }
        // Integer division by a known-non-zero, known-positive
        // divisor on a non-negative dividend is monotone in both
        // operands: the smallest quotient comes from `llo / (rhi-1)`
        // (largest divisor) and the largest from `(lhi-1) / rlo`.
        // Anything else (divisor range includes 0, negative operands)
        // punts to `unknown` rather than guessing.
        ArithOp::Div if rlo > 0 && llo >= 0 => {
            let (Some(div_max), Some(lhi_dec)) = (rhi.checked_sub(1), lhi.checked_sub(1)) else {
                return IntRange::unknown();
            };
            if div_max <= 0 {
                return IntRange::unknown();
            }
            let lo = llo / div_max;
            let hi = lhi_dec / rlo;
            IntRange::from_range(lo, hi + 1)
        }
        // `n % m` on positive `m` and non-negative `n` lives in
        // `[0, m_max)`. Wider analysis (negative dividend, negative
        // modulus) needs careful sign reasoning — punted.
        ArithOp::Mod if rlo > 0 && llo >= 0 => IntRange::from_range(0, rhi),
        _ => IntRange::unknown(),
    }
}

/// The non-negative constant value of `r` when it pins a single
/// point (`[v, v+1)` with `v >= 0`), else `None`. Used to recognise a
/// literal AND-mask operand.
fn const_nonneg(r: &IntRange) -> Option<i64> {
    match (r.lo, r.hi) {
        (Some(lo), Some(hi)) if hi == lo + 1 && lo >= 0 => Some(lo),
        _ => None,
    }
}

/// Combine two `IntRange` operands through a bitwise / shift op.
/// Conservative: tightens only the cases where the operand domain is
/// non-negative; the rest falls through to `unknown` so HIR_OPT's
/// downstream consumers don't accept an over-confident range.
fn apply_bit(op: BitOp, l: &IntRange, r: &IntRange) -> IntRange {
    // `a & C` with a known non-negative constant mask `C` is bounded
    // to `[0, C]` for **any** other operand — even unknown or
    // negative. Masking clears every bit above `C`'s most-significant
    // set bit, and `C >= 0` keeps the result's sign bit clear. This is
    // the one bitwise case that doesn't need both operands bounded, so
    // it runs before the all-bounded gate: it proves `arr[i & (N-1)]`
    // in range against an `N`-slot array regardless of `i`.
    if matches!(op, BitOp::And) {
        if let Some(c) = const_nonneg(l).or_else(|| const_nonneg(r)) {
            return IntRange::from_range(0, c + 1);
        }
    }
    let Some((llo, lhi, rlo, rhi)) = both_bounded(l, r) else {
        return IntRange::unknown();
    };
    match op {
        // `a & b` on non-negative operands cannot exceed `min(a, b)`.
        // The result stays in `[0, min(lhi, rhi))`. Either operand
        // being potentially negative breaks the upper bound (sign
        // extension propagates), so we punt.
        BitOp::And if llo >= 0 && rlo >= 0 => IntRange::from_range(0, lhi.min(rhi)),
        // `a | b` and `a ^ b` on non-negative operands fit in the
        // smallest power-of-two ≥ max(lhi, rhi) - 1, but we don't
        // need bit-width precision here — bounding the result by
        // `2 * max(lhi, rhi)` is sound and trivial.
        BitOp::Or | BitOp::Xor if llo >= 0 && rlo >= 0 => {
            let cap = lhi.max(rhi);
            match cap.checked_mul(2) {
                Some(v) => IntRange::from_range(0, v),
                None => IntRange::unknown(),
            }
        }
        // `a << b` on a non-negative dividend and known constant
        // shift count is exact-ish: shift the whole range by the
        // max count for the upper bound. `checked_shl` only rejects a
        // shift count ≥ the type width — it still *truncates* bits
        // shifted past bit 63, yielding a falsely-low `hi` (e.g.
        // `(2^62) << 4` wraps to 0). A too-low `hi` would license a
        // bounds-check elision on an actually-OOB index, so reconstruct
        // the value (`hi >> shift_max`) and demand it round-trips back
        // to `lhi-1`; any bit loss degrades to `unknown` (= Checked).
        BitOp::Shl if llo >= 0 && rlo >= 0 && rhi > 0 && rhi <= 64 => {
            let shift_max = (rhi - 1) as u32;
            let Some(top) = lhi.checked_sub(1) else {
                return IntRange::unknown();
            };
            match top.checked_shl(shift_max) {
                Some(hi) if hi.checked_shr(shift_max) == Some(top) => match hi.checked_add(1) {
                    Some(hi_excl) => IntRange::from_range(0, hi_excl),
                    None => IntRange::unknown(),
                },
                _ => IntRange::unknown(),
            }
        }
        // `a >> b` on a non-negative dividend shrinks: the largest
        // result is `lhi-1 >> rlo` (smallest shift), the smallest is
        // `0` (or `llo >> (rhi-1)`). `checked_shr` guards the case where
        // the smallest shift equals the type width (`rlo == 64`), which a
        // plain `>>` would turn into a shift-count-overflow panic.
        // On a non-negative dividend `>>>` (logical) and `>>`
        // (arithmetic) coincide — no sign bit to replicate — so both
        // shrink the range identically.
        BitOp::Shr | BitOp::Ushr if llo >= 0 && rlo >= 0 && rhi > 0 && rhi <= 64 => {
            let shift_min = rlo as u32;
            let Some(top) = lhi.checked_sub(1) else {
                return IntRange::unknown();
            };
            let hi = top.checked_shr(shift_min).unwrap_or(0);
            match hi.checked_add(1) {
                Some(hi_excl) => IntRange::from_range(0, hi_excl),
                None => IntRange::unknown(),
            }
        }
        _ => IntRange::unknown(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirArithBinary, HirNodeId, HirType, LocalId};

    fn lit(v: i64) -> HirExpr {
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
        s.bind_local(LocalId::new(3), IntRange::from_range(0, 10));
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
                signedness: axle_hir::ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
            }),
        );
        // 2 + 3 = exact 5 → [5, 6[
        assert_eq!(infer_range(&add, &s), IntRange::exact(5));
    }

    #[test]
    fn and_with_constant_mask_bounds_unknown_operand() {
        use axle_hir::{BitOp, HirBitBinary};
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
                op: BitOp::And,
                lhs: Box::new(x),
                rhs: Box::new(lit(7)),
            }),
        );
        assert_eq!(infer_range(&masked, &s), IntRange::from_range(0, 8));
    }

    #[test]
    fn shift_by_degenerate_range_does_not_panic() {
        use axle_hir::{BitOp, HirBitBinary};
        // A contradictory constraint set (`i >= 64 && i < 10`) can pin a
        // shift count to an empty `[64, 64)` range whose `lo` equals the
        // i64 width. The `checked_shr` guard must absorb that rather than
        // panic on `100 >> 64`.
        let mut s = BoundsScope::new();
        s.bind_local(LocalId::new(7), IntRange::from_range(64, 64));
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
                op: BitOp::Shr,
                lhs: Box::new(lit(100)),
                rhs: Box::new(count),
            }),
        );
        // No panic; an over-wide shift collapses the result to `[0, 1)`.
        assert_eq!(infer_range(&shifted, &s), IntRange::from_range(0, 1));
    }

    #[test]
    fn test_neg_of_i64_min_literal_yields_unknown() {
        use axle_hir::HirUnaryExpr;
        // `-(i64::MIN)` is not representable; the Neg fold must degrade
        // to `unknown` rather than overflow on the `checked_neg` step.
        let s = BoundsScope::new();
        let neg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::Neg,
                operand: Box::new(lit(i64::MIN)),
            }),
        );
        assert_eq!(infer_range(&neg, &s), IntRange::unknown());
    }

    #[test]
    fn test_add_at_i64_max_yields_unknown() {
        // `[i64::MAX, ?) + [1, ?)` overflows the upper-bound addition;
        // the arm must bail to `unknown` instead of wrapping. The
        // `exact(i64::MAX)` lhs already has `hi == None`, so the range
        // is one-sided and `both_bounded` short-circuits — assert the
        // safe degradation either way.
        let s = BoundsScope::new();
        let add = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: axle_hir::ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(lit(i64::MAX)),
                rhs: Box::new(lit(1)),
                unified_ty: HirType::I64,
            }),
        );
        assert_eq!(infer_range(&add, &s), IntRange::unknown());
    }

    #[test]
    fn test_apply_bit_shl_lossy_shift_yields_unknown() {
        use axle_hir::BitOp;
        // `[0, 2^62] << 4`: the top value `2^62 - 1`... actually use a
        // range whose `hi-1` carries a set bit that the 4-bit shift
        // pushes past bit 63. `checked_shl` succeeds but truncates, so
        // the naive arm would report a falsely-low `hi`. The
        // round-trip guard must degrade to `unknown` (= Checked, safe).
        let big = 1i64 << 62; // exclusive hi; top operand = 2^62 - 1
        let l = IntRange::from_range(0, big + 1); // hi-1 == 2^62
        let r = IntRange::from_range(4, 5); // shift count exactly 4
                                            // 2^62 << 4 = 2^66, which truncates to 0 in i64 — lossy.
        assert_eq!(apply_bit(BitOp::Shl, &l, &r), IntRange::unknown());
    }

    #[test]
    fn test_apply_bit_shl_exact_shift_propagates() {
        use axle_hir::BitOp;
        // `[0, 9) << 2`: top operand 8, shifted to 32, no bit loss.
        // Result range is `[0, 33)`.
        let l = IntRange::from_range(0, 9); // hi-1 == 8
        let r = IntRange::from_range(2, 3); // shift count exactly 2
        assert_eq!(apply_bit(BitOp::Shl, &l, &r), IntRange::from_range(0, 33));
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: axle_hir::ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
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

    #[test]
    fn test_apply_arith_mul_mixed_signs_yields_unknown() {
        // `Mul` is only sound when both ranges are non-negative; a
        // negative operand must punt to `unknown` rather than guess.
        let s = BoundsScope::new();
        let e = arith(ArithOp::Mul, lit(-3), lit(4));
        assert_eq!(infer_range(&e, &s), IntRange::unknown());
    }

    #[test]
    fn test_apply_arith_div_propagates_bounds_on_nonneg_operands() {
        // `[10, 10] / [2, 2]` = exact 5.
        let s = BoundsScope::new();
        let e = arith(ArithOp::Div, lit(10), lit(2));
        assert_eq!(infer_range(&e, &s), IntRange::exact(5));
    }

    #[test]
    fn test_apply_arith_div_by_range_including_zero_yields_unknown() {
        // Divisor range `[0, 3)` includes zero (`rlo` is not `> 0`), so the
        // `Div` arm's guard must reject it rather than divide by zero.
        let mut s = BoundsScope::new();
        s.bind_local(LocalId::new(1), IntRange::from_range(0, 3));
        let divisor = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(1)),
        );
        let e = arith(ArithOp::Div, lit(10), divisor);
        assert_eq!(infer_range(&e, &s), IntRange::unknown());
    }

    #[test]
    fn test_apply_arith_mod_bounds_result_by_modulus() {
        // `n % 5` on a non-negative `n`: the `Mod` arm bounds the result
        // by the modulus RANGE's exclusive upper (`rhi`), which for an
        // exact `5` divisor (range `[5, 6)`) is `6` — i.e. `[0, 6)`.
        let s = BoundsScope::new();
        let e = arith(ArithOp::Mod, lit(17), lit(5));
        assert_eq!(infer_range(&e, &s), IntRange::from_range(0, 6));
    }

    #[test]
    fn test_apply_bit_or_bounds_nonneg_operands() {
        use axle_hir::BitOp;
        // `[0, 4) | [0, 8)` bounds to `[0, 2*max(4,8)) = [0, 16)`.
        let l = IntRange::from_range(0, 4);
        let r = IntRange::from_range(0, 8);
        assert_eq!(apply_bit(BitOp::Or, &l, &r), IntRange::from_range(0, 16));
    }

    #[test]
    fn test_apply_bit_xor_bounds_nonneg_operands() {
        use axle_hir::BitOp;
        let l = IntRange::from_range(0, 4);
        let r = IntRange::from_range(0, 8);
        assert_eq!(apply_bit(BitOp::Xor, &l, &r), IntRange::from_range(0, 16));
    }

    #[test]
    fn test_apply_bit_and_negative_operand_yields_unknown() {
        use axle_hir::BitOp;
        // `And` on a negative-including operand (and no constant mask on
        // either side) falls through to `unknown` — the sign-extension
        // caveat documented on the `And` arm.
        let l = IntRange::from_range(-4, 4);
        let r = IntRange::from_range(0, 8);
        assert_eq!(apply_bit(BitOp::And, &l, &r), IntRange::unknown());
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
                signedness: axle_hir::ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(local),
                rhs: Box::new(lit(1)),
                unified_ty: HirType::I32,
            }),
        );
        assert_eq!(infer_range(&add, &s), IntRange::unknown());
        // Sanity: silence unused-mut.
        s.bind_local(LocalId::new(0), IntRange::exact(0));
    }
}
