//! Null-narrowing propagation from `if` conditions: the names a condition proves
//! non-null, marked in the [`NullScope`] of the branch it guards.
//!
//! What a condition proves is the HIR's answer
//! ([`HirExpr::null_tests_when`]). This module keeps the half narrowing reads: a
//! name known to *be* `null` is left as it was.

use axle_hir::expr::{ConditionOutcome, HirExpr, Nullness};

use super::null_scope::NullScope;

/// Tighten `scope` based on the truth of `cond`: the then-branch of an `if`.
pub(crate) fn propagate_from_condition(cond: &HirExpr, scope: &mut NullScope) {
    mark_proven_non_null(cond, ConditionOutcome::Holds, scope);
}

/// Tighten `scope` based on the **falsity** of `cond`: its else-branch, or what
/// follows a guard that leaves.
pub(crate) fn propagate_from_negated_condition(cond: &HirExpr, scope: &mut NullScope) {
    mark_proven_non_null(cond, ConditionOutcome::Fails, scope);
}

fn mark_proven_non_null(cond: &HirExpr, outcome: ConditionOutcome, scope: &mut NullScope) {
    for (name, nullness) in cond.null_tests_when(outcome) {
        match nullness {
            Nullness::NotNull => scope.mark_non_null(name),
            Nullness::Null => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ops::{CmpOp, LogicOp, UnaryOp};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::AccessBytes;

    use axle_hir::expr::{Binding, HirCmpBinary, HirExprKind, HirLogicBinary};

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
        assert!(s.is_non_null(Binding::Local(LocalId::new(0))));
    }

    #[test]
    fn null_ne_local_works_in_either_order() {
        let mut s = NullScope::new();
        propagate_from_condition(&cmp(CmpOp::NotEq, null_lit(), local(2)), &mut s);
        assert!(s.is_non_null(Binding::Local(LocalId::new(2))));
    }

    #[test]
    fn ne_null_marks_param_non_null() {
        let mut s = NullScope::new();
        propagate_from_condition(&cmp(CmpOp::NotEq, param(3), null_lit()), &mut s);
        assert!(s.is_non_null(Binding::Param(ParamId::new(3))));
    }

    #[test]
    fn eq_null_does_not_narrow_then_branch() {
        // `x == null` in the then-branch means x IS null — narrowing
        // should not mark it non-null.
        let mut s = NullScope::new();
        propagate_from_condition(&cmp(CmpOp::Eq, local(0), null_lit()), &mut s);
        assert!(!s.is_non_null(Binding::Local(LocalId::new(0))));
    }

    #[test]
    fn negated_eq_null_marks_local_non_null() {
        // `!(x == null)` ≡ `x != null` — else-branch of `if (x ==
        // null) { … }` proves x non-null.
        let mut s = NullScope::new();
        propagate_from_negated_condition(&cmp(CmpOp::Eq, local(0), null_lit()), &mut s);
        assert!(s.is_non_null(Binding::Local(LocalId::new(0))));
    }

    #[test]
    fn not_eq_null_marks_local_non_null_in_then_branch() {
        // `if (!(x == null))` ≡ `x != null` — the then-branch proves x non-null.
        let mut s = NullScope::new();
        propagate_from_condition(&not(cmp(CmpOp::Eq, local(0), null_lit())), &mut s);
        assert!(s.is_non_null(Binding::Local(LocalId::new(0))));
    }

    #[test]
    fn not_ne_null_does_not_narrow_then_branch() {
        // `if (!(x != null))` ≡ `x == null` — the then-branch knows x IS
        // null, so nothing is proven non-null.
        let mut s = NullScope::new();
        propagate_from_condition(&not(cmp(CmpOp::NotEq, local(0), null_lit())), &mut s);
        assert!(!s.is_non_null(Binding::Local(LocalId::new(0))));
    }

    #[test]
    fn double_negation_marks_local_non_null_in_else_branch() {
        // else-branch of `if (!(x != null))` ≡ `!(!(x != null))` ≡ `x != null`.
        let mut s = NullScope::new();
        propagate_from_negated_condition(&not(cmp(CmpOp::NotEq, local(0), null_lit())), &mut s);
        assert!(s.is_non_null(Binding::Local(LocalId::new(0))));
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
        assert!(s.is_non_null(Binding::Local(LocalId::new(0))));
        assert!(s.is_non_null(Binding::Local(LocalId::new(1))));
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
        assert!(s.is_non_null(Binding::Local(LocalId::new(0))));
        assert!(s.is_non_null(Binding::Local(LocalId::new(1))));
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
                index: FieldIndex::new(0),
                origin: TypeId::new(0),
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        );
        let mut s = NullScope::new();
        propagate_from_condition(&cmp(CmpOp::NotEq, field, null_lit()), &mut s);
        assert!(!s.is_non_null(Binding::Local(LocalId::new(0))));
    }
}
