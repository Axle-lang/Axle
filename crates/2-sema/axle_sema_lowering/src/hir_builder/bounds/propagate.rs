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

use axle_hir_core::ops::{CmpOp, LogicOp, UnaryOp};
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind};

use super::{place_key_of, BoundsScope, PlaceKey};

/// Tighten `scope` based on the truth of `cond`. Idempotent: calling
/// twice with the same condition is harmless.
///
/// Any shape other than the three above proves nothing, so the scope stays as
/// it was: the unknown range keeps the bounds check.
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
            if let Some((key, op, n)) = place_literal_pair(&cb.lhs, &cb.rhs, cb.op) {
                apply_cmp(key, op, n, scope);
            }
            apply_len_bound(&cb.lhs, &cb.rhs, cb.op, scope);
        }
        _ => {}
    }
}

/// Record a symbolic length bound from `i < arr.length` (or its mirror
/// `arr.length > i`). Only the **strict** `<` / `>` form is sound: `i <=
/// arr.length` would admit `i == length`, one past the last valid index.
/// Both the index and the length's receiver must be bare bindings with a
/// [`place_key_of`] identity; anything else records no bound.
fn apply_len_bound(lhs: &HirExpr, rhs: &HirExpr, op: CmpOp, scope: &mut BoundsScope) {
    let (idx, len_recv) = match op {
        CmpOp::Less => (lhs, rhs),
        CmpOp::Greater => (rhs, lhs),
        CmpOp::LessEq | CmpOp::GreaterEq | CmpOp::Eq | CmpOp::NotEq => return,
    };
    let HirExprKind::ArrayLen(recv) = &len_recv.kind else {
        return;
    };
    if let (Some(i), Some(key)) = (place_key_of(idx), place_key_of(&recv.receiver)) {
        scope.bind_len_bound(i, key);
    }
}

/// Normalise a `binding <op> literal` *or* `literal <op> binding` pair to
/// the canonical `(binding, op, literal)` shape, mirroring the comparison
/// op when the literal sits on the left (`5 < i` ≡ `i > 5`). Returns
/// `None` for anything else.
fn place_literal_pair(lhs: &HirExpr, rhs: &HirExpr, op: CmpOp) -> Option<(PlaceKey, CmpOp, i128)> {
    match (place_key_of(lhs), place_key_of(rhs)) {
        (Some(key), None) => int_literal(rhs).map(|n| (key, op, n)),
        (None, Some(key)) => int_literal(lhs).map(|n| (key, mirror_cmp(op), n)),
        _ => None,
    }
}

/// The value of an integer literal, or `None` for anything else.
fn int_literal(expr: &HirExpr) -> Option<i128> {
    match &expr.kind {
        HirExprKind::IntLiteral(n) => Some(*n),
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
/// in `BoundsScope` — skipped intentionally. Any other shape leaves the
/// scope unchanged, which keeps the check.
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
            if let Some((key, op, n)) = place_literal_pair(&cb.lhs, &cb.rhs, cb.op) {
                apply_cmp(key, negate_cmp(op), n, scope);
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

/// Apply a single `binding <op> literal` constraint to `scope`. The op enum is
/// taken as-is; callers (e.g. the negation path) flip the predicate via
/// [`negate_cmp`] before this point.
///
/// Each arm names a kernel narrowing and nothing else. What `i <= n` does to an
/// upper bound — and what it does at `i64::MAX`, where the exclusive form cannot
/// be represented — is the domain's business: spelling the six predicates out
/// over `checked_add` puts an over-narrowed bound one edit away, and an
/// over-narrowed bound elides a check the value needs. `i != n` is not a no-op
/// either — the kernel peels the point when it sits on an endpoint.
fn apply_cmp(key: PlaceKey, op: CmpOp, n: i128, scope: &mut BoundsScope) {
    let bound = Interval::constant(n);
    match op {
        CmpOp::Less => scope.narrow_place(key, |iv| iv.narrow_lt(bound)),
        CmpOp::LessEq => scope.narrow_place(key, |iv| iv.narrow_le(bound)),
        CmpOp::Greater => scope.narrow_place(key, |iv| iv.narrow_gt(bound)),
        CmpOp::GreaterEq => scope.narrow_place(key, |iv| iv.narrow_ge(bound)),
        CmpOp::Eq => scope.narrow_place(key, |iv| iv.narrow_eq(bound)),
        CmpOp::NotEq => scope.narrow_place(key, |iv| iv.narrow_ne(bound)),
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
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::HirLenSource;

    use axle_hir::expr::{HirCmpBinary, HirLogicBinary};

    use super::*;
    use crate::hir_builder::bounds::IntRange;

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn param(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    fn lit(v: i128) -> HirExpr {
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
            HirExprKind::Unary(axle_hir::expr::HirUnaryExpr {
                op: UnaryOp::LogicalNot,
                operand: Box::new(inner),
                exactness: Default::default(),
            }),
        )
    }

    fn cmp(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: ScalarSignedness::default(),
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
        assert_eq!(s.range_of(PlaceKey::Local(0)).unwrap().hi, Some(10));
    }

    #[test]
    fn ge_constrains_lo_inclusive() {
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::GreaterEq, local(0), lit(0)), &mut s);
        assert_eq!(s.range_of(PlaceKey::Local(0)).unwrap().lo, Some(0));
    }

    /// `i <= i64::MAX` records the exclusive `hi = MAX + 1` exactly.
    ///
    /// The half-open upper bound of the widest signed type is one past its
    /// maximum, and the range carries values at the width a literal is carried
    /// at, which holds it. Degrading to "no constraint" is sound, but it forfeits
    /// every elision on a loop bounded by `i64::MAX`: the bound could not be
    /// written down.
    #[test]
    fn test_apply_cmp_le_at_i64_max_records_the_exclusive_bound() {
        let mut s = BoundsScope::new();
        propagate_from_condition(
            &cmp(CmpOp::LessEq, local(0), lit(i128::from(i64::MAX))),
            &mut s,
        );
        let r = s
            .range_of(PlaceKey::Local(0))
            .expect("the bound is representable");
        assert_eq!(r.hi, Some(i128::from(i64::MAX) + 1));
    }

    /// `i == i64::MAX` pins both ends: the singleton `[MAX, MAX + 1)`.
    #[test]
    fn test_apply_cmp_eq_at_i64_max_pins_both_ends() {
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::Eq, local(0), lit(i128::from(i64::MAX))), &mut s);
        let r = s
            .range_of(PlaceKey::Local(0))
            .expect("an equality pins a range");
        assert_eq!(r.lo, Some(i128::from(i64::MAX)));
        assert_eq!(r.hi, Some(i128::from(i64::MAX) + 1));
    }

    #[test]
    fn not_less_constrains_lo_in_then_branch() {
        // `if (!(i < 10))` ≡ `i >= 10` → lower bound 10 in the then-branch.
        let mut s = BoundsScope::new();
        propagate_from_condition(&not(cmp(CmpOp::Less, local(0), lit(10))), &mut s);
        assert_eq!(s.range_of(PlaceKey::Local(0)).unwrap().lo, Some(10));
    }

    #[test]
    fn double_negation_constrains_hi_in_then_branch() {
        // `if (!(!(i < 10)))` ≡ `i < 10` → upper bound 10 in the then-branch.
        let mut s = BoundsScope::new();
        propagate_from_condition(&not(not(cmp(CmpOp::Less, local(0), lit(10)))), &mut s);
        assert_eq!(s.range_of(PlaceKey::Local(0)).unwrap().hi, Some(10));
    }

    #[test]
    fn negated_less_constrains_lo_inclusive() {
        // `!(i < 10)` ≡ `i >= 10` → lower bound 10.
        let mut s = BoundsScope::new();
        propagate_from_negated_condition(&cmp(CmpOp::Less, local(0), lit(10)), &mut s);
        assert_eq!(s.range_of(PlaceKey::Local(0)).unwrap().lo, Some(10));
    }

    #[test]
    fn negated_le_constrains_lo_exclusive() {
        // `!(i <= 10)` ≡ `i > 10` → lower bound 11.
        let mut s = BoundsScope::new();
        propagate_from_negated_condition(&cmp(CmpOp::LessEq, local(0), lit(10)), &mut s);
        assert_eq!(s.range_of(PlaceKey::Local(0)).unwrap().lo, Some(11));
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
        let r = s.range_of(PlaceKey::Local(0)).unwrap();
        assert_eq!(r.lo, Some(0));
        assert_eq!(r.hi, Some(10));
    }

    #[test]
    fn mirror_form_literal_on_left() {
        // `5 < i` ≡ `i > 5` → lower bound 6.
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::Less, lit(5), local(0)), &mut s);
        assert_eq!(s.range_of(PlaceKey::Local(0)).unwrap().lo, Some(6));
    }

    #[test]
    fn mirror_form_le_on_left() {
        // `0 <= i` ≡ `i >= 0` → lower bound 0.
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::LessEq, lit(0), local(0)), &mut s);
        assert_eq!(s.range_of(PlaceKey::Local(0)).unwrap().lo, Some(0));
    }

    #[test]
    fn equality_narrows_both_ends() {
        // `i == 7` → lo = 7, hi = 8 (half-open).
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::Eq, local(0), lit(7)), &mut s);
        let r = s.range_of(PlaceKey::Local(0)).unwrap();
        assert_eq!(r.lo, Some(7));
        assert_eq!(r.hi, Some(8));
    }

    #[test]
    fn negated_equality_does_not_narrow() {
        // `!(i == 7)` ≡ `i != 7` — no range tightening possible.
        let mut s = BoundsScope::new();
        propagate_from_negated_condition(&cmp(CmpOp::Eq, local(0), lit(7)), &mut s);
        assert!(s.range_of(PlaceKey::Local(0)).is_none());
    }

    #[test]
    fn test_propagate_contradictory_constraints_yields_empty_range() {
        // `i >= 10 && i < 5` is a contradiction: the second narrowing meets
        // `[10, +∞)` with `(-∞, 4]` and lands on ⊥. ⊥ is a claim about
        // reachability, not a bound, so it arrives as "unknown" — the answer
        // that keeps the check, not the inverted `[10, 5)` a downstream
        // collapse would have to reject.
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
        let r = s.range_of(PlaceKey::Local(0)).unwrap();
        assert_eq!(
            r,
            IntRange::unknown(),
            "a contradiction is ⊥, and ⊥ reaches the boundary as unknown"
        );
        // The defining property of the dead-code range: `lo >= hi`.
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
        let r = s.range_of(PlaceKey::Local(0)).unwrap();
        assert_eq!(r.lo, Some(0));
        assert_eq!(r.hi, Some(10));
    }

    /// A parameter narrows like a local. `while (n > 0)` over a parameter is
    /// the same proof it is over a local, and the scope's key says so.
    #[test]
    fn test_a_parameter_takes_the_comparison() {
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::Greater, param(0), lit(0)), &mut s);
        assert_eq!(s.range_of(PlaceKey::Param(0)).unwrap().lo, Some(1));
    }

    /// A local and a parameter numbered alike are two bindings, so a proof
    /// about one says nothing about the other.
    #[test]
    fn test_a_parameter_proof_does_not_reach_the_local_of_the_same_number() {
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::Greater, param(0), lit(0)), &mut s);
        assert!(s.range_of(PlaceKey::Local(0)).is_none());
    }

    /// `i < arr.length` binds the symbolic bound when the index is a
    /// parameter, for the same reason.
    #[test]
    fn test_a_parameter_index_takes_a_length_bound() {
        let arr = local(0);
        let len = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArrayLen(axle_hir::expr::HirArrayLen {
                receiver: Box::new(arr),
                len_source: HirLenSource::default(),
            }),
        );
        let mut s = BoundsScope::new();
        propagate_from_condition(&cmp(CmpOp::Less, param(2), len), &mut s);
        assert_eq!(s.len_bound_of(PlaceKey::Param(2)), Some(PlaceKey::Local(0)));
    }
}
