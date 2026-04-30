//! Constraint propagation from `if` conditions.
//!
//! Reads a boolean `HirExpr` and tightens the matching `BoundsScope`
//! entries so the then-branch can prove `arr[i]` against the new
//! bounds. Currently understands:
//!
//! - `i < N` / `i <= N` → upper bound on `i`
//! - `i > N` / `i >= N` → lower bound on `i`
//! - `a && b` → propagate both sides
//!
//! Explicitly skipped:
//! - `||` — would need to merge alternative ranges (intersection,
//!   not union, since the body holds when either alternative does).
//! - else-branch propagation — would need the negated condition,
//!   not implemented in phase 1.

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
                match cb.op {
                    CmpOp::Less => scope.constrain_hi(*id, *n),
                    CmpOp::LessEq => scope.constrain_hi(*id, *n + 1),
                    CmpOp::Greater => scope.constrain_lo(*id, *n + 1),
                    CmpOp::GreaterEq => scope.constrain_lo(*id, *n),
                    _ => {}
                }
            }
        }
        _ => {}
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
