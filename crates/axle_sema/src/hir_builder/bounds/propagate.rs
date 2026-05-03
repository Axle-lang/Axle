//! Constraint propagation from `if` conditions.
//!
//! Reads a boolean `HirExpr` and tightens the matching `BoundsScope`
//! entries so the then-branch can prove `arr[i]` against the new
//! bounds. Understands:
//!
//! - `i < N` / `i <= N` → upper bound on `i`
//! - `i > N` / `i >= N` → lower bound on `i`
//! - `a && b` → propagate both sides
//!
//! For else-branches the dual entry point
//! [`propagate_from_negated_condition`] flips each comparison and
//! recurses through `||` — `!(a && b)` → `!a || !b` is intentionally
//! skipped because tracking disjunctive ranges would require the
//! frame to model unions.

use super::BoundsScope;
use axle_hir::{CmpOp, HirExpr, HirExprKind, LogicOp};

/// Tighten `scope` based on the truth of `cond`. Idempotent: calling
/// twice with the same condition is harmless.
pub fn propagate_from_condition(cond: &HirExpr, scope: &mut BoundsScope) {
    match &cond.kind {
        HirExprKind::LogicBinary(lb) if matches!(lb.op, LogicOp::And) => {
            propagate_from_condition(&lb.lhs, scope);
            propagate_from_condition(&lb.rhs, scope);
        }
        HirExprKind::CmpBinary(cb) => {
            // Match `<local> <op> <int_literal>`. The mirror form
            // (`<int_literal> <op> <local>`) is not yet handled —
            // would require flipping the predicate, which is fine
            // but adds branches without immediate payoff.
            if let (HirExprKind::Local(id), HirExprKind::IntLiteral(n)) =
                (&cb.lhs.kind, &cb.rhs.kind)
            {
                apply_cmp(*id, cb.op, *n, scope);
            }
        }
        _ => {}
    }
}

/// Tighten `scope` based on the **falsity** of `cond` — used by the
/// else-branch of an `if`. Flips each comparison
/// (`<` ↔ `>=`, `<=` ↔ `>`) and recurses through `||` since the
/// negation of an OR is the conjunction of the negated parts.
/// `&&` negation expands to `!a || !b` which would require unions
/// in `BoundsScope` — skipped intentionally.
pub fn propagate_from_negated_condition(cond: &HirExpr, scope: &mut BoundsScope) {
    match &cond.kind {
        // `!(a || b)` ≡ `!a && !b` — propagate both halves negated.
        HirExprKind::LogicBinary(lb) if matches!(lb.op, LogicOp::Or) => {
            propagate_from_negated_condition(&lb.lhs, scope);
            propagate_from_negated_condition(&lb.rhs, scope);
        }
        HirExprKind::CmpBinary(cb) => {
            if let (HirExprKind::Local(id), HirExprKind::IntLiteral(n)) =
                (&cb.lhs.kind, &cb.rhs.kind)
            {
                apply_cmp(*id, negate_cmp(cb.op), *n, scope);
            }
        }
        _ => {}
    }
}

/// Apply a single `local <op> literal` constraint to `scope`. The
/// op enum is taken as-is; callers (e.g. the negation path) flip
/// the predicate via [`negate_cmp`] before this point.
fn apply_cmp(id: axle_hir::LocalId, op: CmpOp, n: i64, scope: &mut BoundsScope) {
    match op {
        CmpOp::Less => scope.constrain_hi(id, n),
        CmpOp::LessEq => scope.constrain_hi(id, n + 1),
        CmpOp::Greater => scope.constrain_lo(id, n + 1),
        CmpOp::GreaterEq => scope.constrain_lo(id, n),
        _ => {}
    }
}

/// Inverse comparison op — `<` ↔ `>=`, `<=` ↔ `>`. Equality and
/// inequality stay unchanged because `!=` doesn't tighten a range
/// (the value lies outside a single point) and `==` would require
/// a single-point range that the scope doesn't model usefully.
fn negate_cmp(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Less => CmpOp::GreaterEq,
        CmpOp::LessEq => CmpOp::Greater,
        CmpOp::Greater => CmpOp::LessEq,
        CmpOp::GreaterEq => CmpOp::Less,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirCmpBinary, HirLogicBinary, HirNodeId, HirType, LocalId};

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn cmp(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        )
    }

    #[test]
    fn less_than_constrains_hi() {
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::Less, local(0), lit(10)), &mut s);
        assert_eq!(s.range_of(LocalId::new(0)).unwrap().hi, Some(10));
    }

    #[test]
    fn ge_constrains_lo_inclusive() {
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::GreaterEq, local(0), lit(0)), &mut s);
        assert_eq!(s.range_of(LocalId::new(0)).unwrap().lo, Some(0));
    }

    #[test]
    fn negated_less_constrains_lo_inclusive() {
        // `!(i < 10)` ≡ `i >= 10` → lower bound 10.
        let mut s = BoundsScope::new();
        propagate_from_negated_condition(&cmp(CmpOp::Less, local(0), lit(10)), &mut s);
        assert_eq!(s.range_of(LocalId::new(0)).unwrap().lo, Some(10));
    }

    #[test]
    fn negated_le_constrains_lo_exclusive() {
        // `!(i <= 10)` ≡ `i > 10` → lower bound 11.
        let mut s = BoundsScope::new();
        propagate_from_negated_condition(&cmp(CmpOp::LessEq, local(0), lit(10)), &mut s);
        assert_eq!(s.range_of(LocalId::new(0)).unwrap().lo, Some(11));
    }

    #[test]
    fn negated_or_propagates_both_sides() {
        // `!(a < 0 || a >= 10)` ≡ `a >= 0 && a < 10`.
        let mut s = BoundsScope::new();
        let cond = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::Or,
                lhs: Box::new(cmp(CmpOp::Less, local(0), lit(0))),
                rhs: Box::new(cmp(CmpOp::GreaterEq, local(0), lit(10))),
            }),
        );
        propagate_from_negated_condition(&cond, &mut s);
        let r = s.range_of(LocalId::new(0)).unwrap();
        assert_eq!(r.lo, Some(0));
        assert_eq!(r.hi, Some(10));
    }

    #[test]
    fn and_propagates_both_sides() {
        let mut s = BoundsScope::new();
        let cond = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::And,
                lhs: Box::new(cmp(CmpOp::GreaterEq, local(0), lit(0))),
                rhs: Box::new(cmp(CmpOp::Less, local(0), lit(10))),
            }),
        );
        propagate_from_condition(&cond, &mut s);
        let r = s.range_of(LocalId::new(0)).unwrap();
        assert_eq!(r.lo, Some(0));
        assert_eq!(r.hi, Some(10));
    }
}
