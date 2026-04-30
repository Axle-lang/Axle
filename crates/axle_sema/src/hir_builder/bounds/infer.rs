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
use axle_hir::{ArithOp, HirExpr, HirExprKind, UnaryOp};

/// Infer a static range for `expr` against the current `scope`.
/// Returns `IntRange::unknown()` for anything we can't prove.
pub fn infer_range(expr: &HirExpr, scope: &BoundsScope) -> IntRange {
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
        _ => IntRange::unknown(),
    }
}

/// Combine two `IntRange` operands through an arithmetic op. Each
/// arm requires both ranges to be fully bounded — anything else
/// short-circuits to `unknown` rather than guessing.
fn apply_arith(op: ArithOp, l: &IntRange, r: &IntRange) -> IntRange {
    let (Some(llo), Some(lhi), Some(rlo), Some(rhi)) = (l.lo, l.hi, r.lo, r.hi) else {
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
            }),
        );
        // 2 + 3 = exact 5 → [5, 6[
        assert_eq!(infer_range(&add, &s), IntRange::exact(5));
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
            }),
        );
        assert_eq!(infer_range(&add, &s), IntRange::unknown());
        // Sanity: silence unused-mut.
        s.bind_local(LocalId::new(0), IntRange::exact(0));
    }
}
