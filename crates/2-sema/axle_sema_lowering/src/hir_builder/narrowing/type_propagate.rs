//! `is`-narrowing propagation from `if` / `while` conditions.
//!
//! Reads a bool `HirExpr` and records, in the supplied [`TypeScope`],
//! which `Local` / `Param` bindings a true (or, for the else-branch,
//! false) condition proves to be a specific subclass. Understands:
//!
//! - `x is T` → narrow `x` to `T`
//! - `a && b` → propagate both sides (intersection of facts)
//! - `!cond` → the falsity of `cond` (double-negation re-enters the
//!   positive path, so the else of `if (x !is T)` proves `x is T`)
//!
//! The negated entry point [`propagate_from_negated_condition`] handles
//! the else-branch dual:
//!
//! - `!(a || b)` ≡ `!a && !b` → propagate both halves negated
//! - `!(!cond)` ≡ `cond` → propagate the positive
//! - a bare `x is T` known **false** gives no positive type for `x`, so
//!   it narrows nothing.
//!
//! Marks unconditionally — the *downward-only* guard (a proof may only
//! narrow toward a subclass, never widen or cross to an unrelated
//! class) is applied at consumption in
//! [`crate::hir_builder::expr::leaves::identifier`], where the declared
//! type and the class hierarchy are both in hand. Mirrors the structure
//! of [`crate::hir_builder::null_propagate`].

use axle_hir_core::ops::{LogicOp, UnaryOp};

use axle_hir::expr::{HirExpr, HirExprKind, HirTypeCheck};

use super::type_scope::{TypeKey, TypeScope};

/// Tighten `scope` based on the truth of `cond`. Idempotent: `mark` is
/// a map insert, so calling twice with the same condition is harmless.
pub(crate) fn propagate_from_condition(cond: &HirExpr, scope: &mut TypeScope) {
    match &cond.kind {
        HirExprKind::LogicBinary(lb) if matches!(lb.op, LogicOp::And) => {
            propagate_from_condition(&lb.lhs, scope);
            propagate_from_condition(&lb.rhs, scope);
        }
        // `!(…)` in a then-branch is the falsity of its operand.
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::LogicalNot) => {
            propagate_from_negated_condition(&u.operand, scope);
        }
        // A `TypeCheck` node is always the positive `x is T` form —
        // `x !is T` lowers to `!(x is T)` and is handled by the
        // `LogicalNot` arm above, which recurses through the negated
        // path and recovers no positive fact.
        HirExprKind::TypeCheck(tc) => apply_type_check(tc, scope),
        _ => {}
    }
}

/// Tighten `scope` based on the **falsity** of `cond` — the else-branch
/// of an `if`. `!(x is T)` proves nothing positive about `x`; the only
/// facts recovered are through `!(a || b)` and the double negation
/// `!(!cond)`.
pub(crate) fn propagate_from_negated_condition(cond: &HirExpr, scope: &mut TypeScope) {
    match &cond.kind {
        HirExprKind::LogicBinary(lb) if matches!(lb.op, LogicOp::Or) => {
            propagate_from_negated_condition(&lb.lhs, scope);
            propagate_from_negated_condition(&lb.rhs, scope);
        }
        // `!(!cond)` ≡ `cond` — the else of `if (b !is T)` proves `b is T`.
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::LogicalNot) => {
            propagate_from_condition(&u.operand, scope);
        }
        _ => {}
    }
}

/// `local-or-param is T` → narrow that binding to its declared wrapper
/// rebuilt around `T`. Anything else (a field read, a call result, two
/// expressions, …) has no stable identity to track, so it narrows
/// nothing.
fn apply_type_check(tc: &HirTypeCheck, scope: &mut TypeScope) {
    let Some(key) = binding_key(&tc.expr) else {
        return;
    };
    scope.mark(key, tc.expr.ty.with_class_id(tc.against));
}

fn binding_key(expr: &HirExpr) -> Option<TypeKey> {
    match &expr.kind {
        HirExprKind::Local(id) => Some(TypeKey::Local(*id)),
        HirExprKind::Param(id) => Some(TypeKey::Param(*id)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirLogicBinary, HirUnaryExpr};

    use super::*;

    fn class_local(id: u32, class: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::User(TypeId::new(class)))),
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn is_check(recv: HirExpr, against: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::TypeCheck(HirTypeCheck {
                expr: Box::new(recv),
                against: TypeId::new(against),
            }),
        )
    }

    fn not(inner: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::LogicalNot,
                operand: Box::new(inner),
                exactness: Default::default(),
            }),
        )
    }

    fn narrowed_class(scope: &TypeScope, local: u32) -> Option<u32> {
        scope
            .narrowed(TypeKey::Local(LocalId::new(local)))
            .and_then(|ty| ty.peel_class_id())
            .map(|id| id.0)
    }

    #[test]
    fn is_check_narrows_local_to_subclass() {
        let mut s = TypeScope::new();
        propagate_from_condition(&is_check(class_local(0, 2), 9), &mut s);
        assert_eq!(narrowed_class(&s, 0), Some(9));
    }

    #[test]
    fn narrowed_type_keeps_the_declared_wrapper() {
        // `HeapOwned<Biome>` narrowed by `is Dirt` stays `HeapOwned<Dirt>`.
        let mut s = TypeScope::new();
        propagate_from_condition(&is_check(class_local(0, 2), 9), &mut s);
        let ty = s.narrowed(TypeKey::Local(LocalId::new(0))).unwrap();
        assert!(matches!(ty, HirType::HeapOwned(_)));
    }

    #[test]
    fn and_propagates_both_sides() {
        let mut s = TypeScope::new();
        let cond = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::And,
                lhs: Box::new(is_check(class_local(0, 2), 9)),
                rhs: Box::new(is_check(class_local(1, 2), 5)),
            }),
        );
        propagate_from_condition(&cond, &mut s);
        assert_eq!(narrowed_class(&s, 0), Some(9));
        assert_eq!(narrowed_class(&s, 1), Some(5));
    }

    #[test]
    fn bare_is_does_not_narrow_else_branch() {
        // `if (b is Dirt) {} else { /* nothing proven */ }`.
        let mut s = TypeScope::new();
        propagate_from_negated_condition(&is_check(class_local(0, 2), 9), &mut s);
        assert_eq!(narrowed_class(&s, 0), None);
    }

    #[test]
    fn not_is_narrows_else_branch_via_double_negation() {
        // `if (b !is Dirt) {} else { /* b is Dirt */ }` — the else gets
        // the negation of `!(b is Dirt)`, i.e. `b is Dirt`.
        let mut s = TypeScope::new();
        propagate_from_negated_condition(&not(is_check(class_local(0, 2), 9)), &mut s);
        assert_eq!(narrowed_class(&s, 0), Some(9));
    }

    #[test]
    fn not_is_does_not_narrow_then_branch() {
        // The then-branch of `if (b !is Dirt)` knows `b` is NOT Dirt —
        // nothing positive to narrow to.
        let mut s = TypeScope::new();
        propagate_from_condition(&not(is_check(class_local(0, 2), 9)), &mut s);
        assert_eq!(narrowed_class(&s, 0), None);
    }
}
