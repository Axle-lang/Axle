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
                } => IntRange::from_range(-(hi - 1), -lo + 1),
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
        ArithOp::Add => match (llo.checked_add(rlo), lhi.checked_add(rhi).map(|x| x - 1)) {
            (Some(lo), Some(hi)) => IntRange::from_range(lo, hi),
            _ => IntRange::unknown(),
        },
        // [a, b[ - [c, d[  =  [a-(d-1), (b-1)-c+1[  =  [a-d+1, b-c[
        ArithOp::Sub => match (llo.checked_sub(rhi - 1), lhi.checked_sub(rlo)) {
            (Some(lo), Some(hi)) => IntRange::from_range(lo, hi),
            _ => IntRange::unknown(),
        },
        // Multiplication is only monotonic on non-negative ranges.
        // Mixed signs would require min/max over the four corner
        // products; punt to `unknown` until a real use case lands.
        ArithOp::Mul if llo >= 0 && rlo >= 0 => {
            match (llo.checked_mul(rlo), (lhi - 1).checked_mul(rhi - 1)) {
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
            let div_max = rhi - 1;
            if div_max <= 0 {
                return IntRange::unknown();
            }
            let lo = llo / div_max;
            let hi = (lhi - 1) / rlo;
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
        // max count for the upper bound. Anything else punts.
        BitOp::Shl if llo >= 0 && rlo >= 0 && rhi > 0 && rhi <= 64 => {
            let shift_max = (rhi - 1) as u32;
            match (lhi - 1).checked_shl(shift_max) {
                Some(hi) => IntRange::from_range(0, hi + 1),
                None => IntRange::unknown(),
            }
        }
        // `a >> b` on a non-negative dividend shrinks: the largest
        // result is `lhi-1 >> rlo` (smallest shift), the smallest is
        // `0` (or `llo >> (rhi-1)`). `checked_shr` guards the case where
        // the smallest shift equals the type width (`rlo == 64`), which a
        // plain `>>` would turn into a shift-count-overflow panic.
        BitOp::Shr if llo >= 0 && rlo >= 0 && rhi > 0 && rhi <= 64 => {
            let shift_min = rlo as u32;
            let hi = (lhi - 1).checked_shr(shift_min).unwrap_or(0);
            IntRange::from_range(0, hi + 1)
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
