//! Null-narrowing propagation from `if` conditions.
//!
//! Reads a bool `HirExpr` and marks bindings as proven non-null
//! in the supplied [`NullScope`]. Understands:
//!
//! - `x != null` / `null != x` → `x` non-null
//! - `a && b` → propagate both sides (intersection of facts)
//! - `!cond` → the falsity of `cond` (double-negation re-enters the
//!   positive path, so the then-branch of `if (!(x == null))` proves
//!   `x` non-null)
//!
//! The negated entry point [`propagate_from_negated_condition`]
//! handles the else-branch dual:
//!
//! - `!(x == null)` ≡ `x != null` → `x` non-null
//! - `!(a || b)` ≡ `!a && !b` → propagate both halves negated
//! - `!(!cond)` ≡ `cond` → propagate the positive
//!
//! `&&` negation expands to `!a || !b` — a disjunctive set of facts
//! that the flat [`NullScope`] can't represent without unions, so
//! that branch is intentionally skipped (matches the choice made by
//! [`crate::hir_builder::bounds::propagate`]).

use axle_hir_core::ops::{CmpOp, LogicOp, UnaryOp};

use axle_hir::expr::{HirExpr, HirExprKind};

use super::null_scope::{NullKey, NullScope};

/// Tighten `scope` based on the truth of `cond`. Idempotent: calling
/// twice with the same condition is harmless — `mark_non_null` is a
/// set insert.
pub(crate) fn propagate_from_condition(cond: &HirExpr, scope: &mut NullScope) {
    match &cond.kind {
        HirExprKind::LogicBinary(lb) if matches!(lb.op, LogicOp::And) => {
            propagate_from_condition(&lb.lhs, scope);
            propagate_from_condition(&lb.rhs, scope);
        }
        // `!(…)` in a then-branch is the falsity of its operand, so
        // `!(x == null)` re-enters the negated path and proves `x` non-null.
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::LogicalNot) => {
            propagate_from_negated_condition(&u.operand, scope);
        }
        HirExprKind::CmpBinary(cb) => apply_null_cmp(cb.op, &cb.lhs, &cb.rhs, scope),
        _ => {}
    }
}

/// Tighten `scope` based on the **falsity** of `cond` — used by the
/// else-branch of an `if`. Flips the comparison op (`==` ↔ `!=`)
/// before delegating so `!(x == null)` ≡ `x != null` marks `x` as
/// non-null in the else frame.
pub(crate) fn propagate_from_negated_condition(cond: &HirExpr, scope: &mut NullScope) {
    match &cond.kind {
        // `!(a || b)` ≡ `!a && !b` — propagate both halves negated.
        HirExprKind::LogicBinary(lb) if matches!(lb.op, LogicOp::Or) => {
            propagate_from_negated_condition(&lb.lhs, scope);
            propagate_from_negated_condition(&lb.rhs, scope);
        }
        // `!(!cond)` ≡ `cond` — the else of `if (!(x != null))` proves
        // `x` non-null through the positive path.
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::LogicalNot) => {
            propagate_from_condition(&u.operand, scope);
        }
        HirExprKind::CmpBinary(cb) => apply_null_cmp(negate_cmp(cb.op), &cb.lhs, &cb.rhs, scope),
        _ => {}
    }
}

/// `local <op> null` → mark `local` non-null when `op == NotEq`.
/// `null <op> local` is symmetric and accepted in either order so
/// `null != x` works the same as `x != null`. Other ops (`==`,
/// `<`, …) tighten nothing — they either don't constrain nullness
/// or model the equality direction the negation entry point will
/// flip.
fn apply_null_cmp(op: CmpOp, lhs: &HirExpr, rhs: &HirExpr, scope: &mut NullScope) {
    if !matches!(op, CmpOp::NotEq) {
        return;
    }
    if let Some(key) = key_compared_to_null(lhs, rhs) {
        scope.mark_non_null(key);
    }
}

/// Recognise either `local-or-param != null` or `null !=
/// local-or-param` and return the binding's key. Anything else
/// (field reads, call results, two non-null operands, …) yields
/// `None` — narrowing requires a stable identity on at least one
/// side and a literal `null` on the other.
fn key_compared_to_null(lhs: &HirExpr, rhs: &HirExpr) -> Option<NullKey> {
    match (&lhs.kind, &rhs.kind) {
        (HirExprKind::Local(id), HirExprKind::NullLiteral) => Some(NullKey::Local(*id)),
        (HirExprKind::Param(id), HirExprKind::NullLiteral) => Some(NullKey::Param(*id)),
        (HirExprKind::NullLiteral, HirExprKind::Local(id)) => Some(NullKey::Local(*id)),
        (HirExprKind::NullLiteral, HirExprKind::Param(id)) => Some(NullKey::Param(*id)),
        _ => None,
    }
}

/// Inverse of `==` / `!=`. Other ops are returned unchanged because
/// the propagator skips them anyway, so the negation is a no-op
/// either way.
fn negate_cmp(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Eq => CmpOp::NotEq,
        CmpOp::NotEq => CmpOp::Eq,
        CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => op,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::AccessBytes;

    use axle_hir::expr::{HirCmpBinary, HirLogicBinary};

    use super::*;

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Nullable(Box::new(HirType::I32)),
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn param(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Nullable(Box::new(HirType::I32)),
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    fn null_lit() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Nullable(Box::new(HirType::Unit)),
            HirExprKind::NullLiteral,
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
    fn ne_null_marks_local_non_null() {
        let mut s = NullScope::new();
        propagate_from_condition(&cmp(CmpOp::NotEq, local(0), null_lit()), &mut s);
        assert!(s.is_non_null(NullKey::Local(LocalId::new(0))));
    }

    #[test]
    fn null_ne_local_works_in_either_order() {
        let mut s = NullScope::new();
        propagate_from_condition(&cmp(CmpOp::NotEq, null_lit(), local(2)), &mut s);
        assert!(s.is_non_null(NullKey::Local(LocalId::new(2))));
    }

    #[test]
    fn ne_null_marks_param_non_null() {
        let mut s = NullScope::new();
        propagate_from_condition(&cmp(CmpOp::NotEq, param(3), null_lit()), &mut s);
        assert!(s.is_non_null(NullKey::Param(ParamId::new(3))));
    }

    #[test]
    fn eq_null_does_not_narrow_then_branch() {
        // `x == null` in the then-branch means x IS null — narrowing
        // should not mark it non-null.
        let mut s = NullScope::new();
        propagate_from_condition(&cmp(CmpOp::Eq, local(0), null_lit()), &mut s);
        assert!(!s.is_non_null(NullKey::Local(LocalId::new(0))));
    }

    #[test]
    fn negated_eq_null_marks_local_non_null() {
        // `!(x == null)` ≡ `x != null` — else-branch of `if (x ==
        // null) { … }` proves x non-null.
        let mut s = NullScope::new();
        propagate_from_negated_condition(&cmp(CmpOp::Eq, local(0), null_lit()), &mut s);
        assert!(s.is_non_null(NullKey::Local(LocalId::new(0))));
    }

    #[test]
    fn not_eq_null_marks_local_non_null_in_then_branch() {
        // `if (!(x == null))` ≡ `x != null` — the then-branch proves x non-null.
        let mut s = NullScope::new();
        propagate_from_condition(&not(cmp(CmpOp::Eq, local(0), null_lit())), &mut s);
        assert!(s.is_non_null(NullKey::Local(LocalId::new(0))));
    }

    #[test]
    fn not_ne_null_does_not_narrow_then_branch() {
        // `if (!(x != null))` ≡ `x == null` — the then-branch knows x IS
        // null, so nothing is proven non-null.
        let mut s = NullScope::new();
        propagate_from_condition(&not(cmp(CmpOp::NotEq, local(0), null_lit())), &mut s);
        assert!(!s.is_non_null(NullKey::Local(LocalId::new(0))));
    }

    #[test]
    fn double_negation_marks_local_non_null_in_else_branch() {
        // else-branch of `if (!(x != null))` ≡ `!(!(x != null))` ≡ `x != null`.
        let mut s = NullScope::new();
        propagate_from_negated_condition(&not(cmp(CmpOp::NotEq, local(0), null_lit())), &mut s);
        assert!(s.is_non_null(NullKey::Local(LocalId::new(0))));
    }

    #[test]
    fn and_propagates_both_sides() {
        let mut s = NullScope::new();
        let cond = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::And,
                lhs: Box::new(cmp(CmpOp::NotEq, local(0), null_lit())),
                rhs: Box::new(cmp(CmpOp::NotEq, local(1), null_lit())),
            }),
        );
        propagate_from_condition(&cond, &mut s);
        assert!(s.is_non_null(NullKey::Local(LocalId::new(0))));
        assert!(s.is_non_null(NullKey::Local(LocalId::new(1))));
    }

    #[test]
    fn negated_or_propagates_both_sides() {
        // `!(x == null || y == null)` ≡ `x != null && y != null`.
        let mut s = NullScope::new();
        let cond = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::Or,
                lhs: Box::new(cmp(CmpOp::Eq, local(0), null_lit())),
                rhs: Box::new(cmp(CmpOp::Eq, local(1), null_lit())),
            }),
        );
        propagate_from_negated_condition(&cond, &mut s);
        assert!(s.is_non_null(NullKey::Local(LocalId::new(0))));
        assert!(s.is_non_null(NullKey::Local(LocalId::new(1))));
    }

    #[test]
    fn field_access_is_not_narrowed() {
        use axle_hir_core::ids::TypeId;

        // Sema deliberately doesn't narrow on `obj.f != null` — a
        // second read of `obj.f` could observe a different value if
        // `f` is a mutable field, so the proof would be unsound
        // without a purity analysis.
        use axle_hir::expr::HirFieldExpr;
        let field = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Nullable(Box::new(HirType::I32)),
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(local(0)),
                index: 0,
                origin: TypeId::new(0),
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        );
        let mut s = NullScope::new();
        propagate_from_condition(&cmp(CmpOp::NotEq, field, null_lit()), &mut s);
        assert!(!s.is_non_null(NullKey::Local(LocalId::new(0))));
    }
}
