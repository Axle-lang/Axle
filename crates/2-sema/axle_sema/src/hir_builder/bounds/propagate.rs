//! Constraint propagation from `if` conditions.
//!
//! Reads a bool `HirExpr` and tightens the matching `BoundsScope`
//! entries so the then-branch can prove `arr[i]` against the new
//! bounds. Understands:
//!
//! - `i < N` / `i <= N` → upper bound on `i`
//! - `i > N` / `i >= N` → lower bound on `i`
//! - `a && b` → propagate both sides
//! - `!cond` → the falsity of `cond` (double-negation re-enters the
//!   positive path, so the then-branch of `if (!(i < 10))` proves
//!   `i >= 10`)
//!
//! For else-branches the dual entry point
//! [`propagate_from_negated_condition`] flips each comparison and
//! recurses through `||` — `!(a && b)` → `!a || !b` is intentionally
//! skipped because tracking disjunctive ranges would require the
//! frame to model unions.

use super::{len_key_of, BoundsScope};
use axle_hir::{CmpOp, HirExpr, HirExprKind, LogicOp, UnaryOp};

/// Tighten `scope` based on the truth of `cond`. Idempotent: calling
/// twice with the same condition is harmless.
pub(crate) fn propagate_from_condition(cond: &HirExpr, scope: &mut BoundsScope) {
    match &cond.kind {
        HirExprKind::LogicBinary(lb) if matches!(lb.op, LogicOp::And) => {
            propagate_from_condition(&lb.lhs, scope);
            propagate_from_condition(&lb.rhs, scope);
        }
        // `!(…)` in a then-branch is the falsity of its operand, so
        // `if (!(i < 10))` re-enters the negated path and proves `i >= 10`.
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::LogicalNot) => {
            propagate_from_negated_condition(&u.operand, scope);
        }
        HirExprKind::CmpBinary(cb) => {
            if let Some((id, op, n)) = local_literal_pair(&cb.lhs, &cb.rhs, cb.op) {
                apply_cmp(id, op, n, scope);
            }
            apply_len_bound(&cb.lhs, &cb.rhs, cb.op, scope);
        }
        _ => {}
    }
}

/// Record a symbolic length bound from `i < arr.length` (or its mirror
/// `arr.length > i`). Only the **strict** `<` / `>` form is sound: `i <=
/// arr.length` would admit `i == length`, one past the last valid index.
/// The index must be a bare `Local` and the length's receiver a place
/// with a [`len_key_of`] identity; anything else records no bound.
fn apply_len_bound(lhs: &HirExpr, rhs: &HirExpr, op: CmpOp, scope: &mut BoundsScope) {
    let (idx, len_recv) = match op {
        CmpOp::Less => (lhs, rhs),
        CmpOp::Greater => (rhs, lhs),
        _ => return,
    };
    let (HirExprKind::Local(i), HirExprKind::ArrayLen(recv)) = (&idx.kind, &len_recv.kind) else {
        return;
    };
    if let Some(key) = len_key_of(&recv.receiver) {
        scope.bind_len_bound(*i, key);
    }
}

/// Normalise a `local <op> literal` *or* `literal <op> local` pair to
/// the canonical `(local, op, literal)` shape, mirroring the comparison
/// op when the literal sits on the left (`5 < i` ≡ `i > 5`). Returns
/// `None` for anything else.
fn local_literal_pair(
    lhs: &HirExpr,
    rhs: &HirExpr,
    op: CmpOp,
) -> Option<(axle_hir::LocalId, CmpOp, i64)> {
    match (&lhs.kind, &rhs.kind) {
        (HirExprKind::Local(id), HirExprKind::IntLiteral(n)) => Some((*id, op, *n)),
        (HirExprKind::IntLiteral(n), HirExprKind::Local(id)) => Some((*id, mirror_cmp(op), *n)),
        _ => None,
    }
}

/// Mirror a comparison op across its operands: `5 < i` viewed from the
/// local's side is `i > 5`. `Eq` / `NotEq` are symmetric and stay as-is.
fn mirror_cmp(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Less => CmpOp::Greater,
        CmpOp::LessEq => CmpOp::GreaterEq,
        CmpOp::Greater => CmpOp::Less,
        CmpOp::GreaterEq => CmpOp::LessEq,
        CmpOp::Eq => CmpOp::Eq,
        CmpOp::NotEq => CmpOp::NotEq,
    }
}

/// Tighten `scope` based on the **falsity** of `cond` — used by the
/// else-branch of an `if`. Flips each comparison
/// (`<` ↔ `>=`, `<=` ↔ `>`) and recurses through `||` since the
/// negation of an OR is the conjunction of the negated parts.
/// `&&` negation expands to `!a || !b` which would require unions
/// in `BoundsScope` — skipped intentionally.
pub(crate) fn propagate_from_negated_condition(cond: &HirExpr, scope: &mut BoundsScope) {
    match &cond.kind {
        // `!(a || b)` ≡ `!a && !b` — propagate both halves negated.
        HirExprKind::LogicBinary(lb) if matches!(lb.op, LogicOp::Or) => {
            propagate_from_negated_condition(&lb.lhs, scope);
            propagate_from_negated_condition(&lb.rhs, scope);
        }
        // `!(!cond)` ≡ `cond` — the else of `if (!(i >= 10))` proves
        // `i >= 10` through the positive path.
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::LogicalNot) => {
            propagate_from_condition(&u.operand, scope);
        }
        HirExprKind::CmpBinary(cb) => {
            if let Some((id, op, n)) = local_literal_pair(&cb.lhs, &cb.rhs, cb.op) {
                apply_cmp(id, negate_cmp(op), n, scope);
            }
            // The negated form of a length compare: `!(i >= arr.length)` is
            // `i < arr.length`, the guard-clause shape
            // `if (i >= arr.length) return;`. Apply the length bound under
            // the flipped predicate so the fall-through elides `arr[i]`.
            apply_len_bound(&cb.lhs, &cb.rhs, negate_cmp(cb.op), scope);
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
        // `n + 1` overflows at `i64::MAX`. Saturating would over-narrow
        // `hi` and could elide a needed bounds check, so the constraint
        // is simply skipped when it can't be represented — leaving the
        // bound unconstrained is the sound (conservative) choice.
        CmpOp::LessEq => {
            if let Some(h) = n.checked_add(1) {
                scope.constrain_hi(id, h);
            }
        }
        CmpOp::Greater => {
            if let Some(l) = n.checked_add(1) {
                scope.constrain_lo(id, l);
            }
        }
        CmpOp::GreaterEq => scope.constrain_lo(id, n),
        // `i == N` narrows both ends to the single point `[N, N+1)`,
        // matching the half-open convention `constrain_hi` already
        // uses (`hi` is exclusive). At `i64::MAX` the exclusive upper
        // can't be represented, so only the lower bound is pinned.
        CmpOp::Eq => {
            scope.constrain_lo(id, n);
            if let Some(h) = n.checked_add(1) {
                scope.constrain_hi(id, h);
            }
        }
        // `i != N` cannot tighten an interval — the resulting set is
        // disjoint and `BoundsScope` only models a single half-open
        // range. Documented arm so the match stays exhaustive.
        CmpOp::NotEq => {}
    }
}

/// Inverse comparison op — `<` ↔ `>=`, `<=` ↔ `>`, `==` ↔ `!=`.
fn negate_cmp(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Less => CmpOp::GreaterEq,
        CmpOp::LessEq => CmpOp::Greater,
        CmpOp::Greater => CmpOp::LessEq,
        CmpOp::GreaterEq => CmpOp::Less,
        CmpOp::Eq => CmpOp::NotEq,
        CmpOp::NotEq => CmpOp::Eq,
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

    fn not(inner: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::Unary(axle_hir::HirUnaryExpr {
                op: UnaryOp::LogicalNot,
                operand: Box::new(inner),
            }),
        )
    }

    fn cmp(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: axle_hir::ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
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
    fn test_apply_cmp_le_at_i64_max_leaves_hi_unconstrained() {
        // `i <= i64::MAX` would compute an exclusive `hi = MAX + 1`,
        // which overflows. The constraint is skipped (the bound stays
        // unknown) rather than over-narrowed or wrapped.
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::LessEq, local(0), lit(i64::MAX)), &mut s);
        // No constraint was recorded, so the local has no range entry.
        assert!(s.range_of(LocalId::new(0)).is_none());
    }

    #[test]
    fn test_apply_cmp_eq_at_i64_max_pins_lo_only() {
        // `i == i64::MAX` pins the lower bound but cannot represent the
        // exclusive upper (`MAX + 1`); `hi` stays unknown.
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::Eq, local(0), lit(i64::MAX)), &mut s);
        let r = s.range_of(LocalId::new(0)).unwrap();
        assert_eq!(r.lo, Some(i64::MAX));
        assert_eq!(r.hi, None);
    }

    #[test]
    fn not_less_constrains_lo_in_then_branch() {
        // `if (!(i < 10))` ≡ `i >= 10` → lower bound 10 in the then-branch.
        let mut s = BoundsScope::new();
        propagate_from_condition(&not(cmp(CmpOp::Less, local(0), lit(10))), &mut s);
        assert_eq!(s.range_of(LocalId::new(0)).unwrap().lo, Some(10));
    }

    #[test]
    fn double_negation_constrains_hi_in_then_branch() {
        // `if (!(!(i < 10)))` ≡ `i < 10` → upper bound 10 in the then-branch.
        let mut s = BoundsScope::new();
        propagate_from_condition(&not(not(cmp(CmpOp::Less, local(0), lit(10)))), &mut s);
        assert_eq!(s.range_of(LocalId::new(0)).unwrap().hi, Some(10));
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
    fn mirror_form_literal_on_left() {
        // `5 < i` ≡ `i > 5` → lower bound 6.
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::Less, lit(5), local(0)), &mut s);
        assert_eq!(s.range_of(LocalId::new(0)).unwrap().lo, Some(6));
    }

    #[test]
    fn mirror_form_le_on_left() {
        // `0 <= i` ≡ `i >= 0` → lower bound 0.
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::LessEq, lit(0), local(0)), &mut s);
        assert_eq!(s.range_of(LocalId::new(0)).unwrap().lo, Some(0));
    }

    #[test]
    fn equality_narrows_both_ends() {
        // `i == 7` → lo = 7, hi = 8 (half-open).
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::Eq, local(0), lit(7)), &mut s);
        let r = s.range_of(LocalId::new(0)).unwrap();
        assert_eq!(r.lo, Some(7));
        assert_eq!(r.hi, Some(8));
    }

    #[test]
    fn negated_equality_does_not_narrow() {
        // `!(i == 7)` ≡ `i != 7` — no range tightening possible.
        let mut s = BoundsScope::new();
        propagate_from_negated_condition(&cmp(CmpOp::Eq, local(0), lit(7)), &mut s);
        assert!(s.range_of(LocalId::new(0)).is_none());
    }

    #[test]
    fn test_propagate_contradictory_constraints_yields_empty_range() {
        // `i >= 10 && i < 5` narrows `lo` up to 10 and `hi` down to 5,
        // producing an empty range (`lo >= hi`). The body it guards is
        // dead code; `check_index_access` collapses such a range to
        // unknown rather than proving or disproving an access.
        let mut s = BoundsScope::new();
        let cond = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::And,
                lhs: Box::new(cmp(CmpOp::GreaterEq, local(0), lit(10))),
                rhs: Box::new(cmp(CmpOp::Less, local(0), lit(5))),
            }),
        );
        propagate_from_condition(&cond, &mut s);
        let r = s.range_of(LocalId::new(0)).unwrap();
        assert_eq!(r.lo, Some(10));
        assert_eq!(r.hi, Some(5));
        // The defining property of the dead-code range: `lo >= hi`.
        assert!(r.lo.unwrap() >= r.hi.unwrap());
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
