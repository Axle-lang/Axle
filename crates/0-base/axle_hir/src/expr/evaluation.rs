//! Whether an expression may be evaluated again, or in another position, without
//! anyone being able to tell: `HirExpr::is_binding_place`,
//! `HirExpr::is_repeatable_operand` and `HirArithBinary::can_trap`.
//!
//! Pure and read-only, and read the *shape* accessors in
//! [`super::predicates`] (`is_repeatable_operand` over
//! [`HirExpr::trivial_leaf_children`]) rather than keeping a second copy of the
//! shape match.
//!
//! Each predicate answers the safe way for the shape it does not know, and
//! "safe" points in opposite directions. `is_binding_place` and
//! `is_repeatable_operand` are whitelists: a shape outside one answers `false`,
//! which is the **conservative** verdict, so a new `HirExprKind` keeps the safe
//! lowering until it is classified. `can_trap` is a blacklist narrowed to the two
//! guarded operations (`/` and `%`): a shape outside them answers `false`, the
//! **permissive** verdict "does not abort". That is sound only because every other
//! arithmetic operation the language offers is total — integer `+ - * <<` and
//! `neg` wrap rather than trap — so a new operation must itself be total before
//! `false` is the right answer for it.

use crate::expr::{HirArithBinary, HirExpr, HirExprKind};
use crate::ops::{ArithOp, CastKind};

impl HirExpr {
    /// `true` for a name, or a field read down a chain of names.
    ///
    /// A field of a held object is storage its owner keeps, so reading it is as
    /// unobservable as reading the name itself. An index or a call anywhere in
    /// the chain can throw or act, and a cast may be a shared-handle view that
    /// hides an ownership step: all are refused.
    pub fn is_binding_place(&self) -> bool {
        if let HirExprKind::Field(field) = &self.kind {
            return field.receiver.is_binding_place();
        }
        matches!(
            self.kind,
            HirExprKind::Local(_)
                | HirExprKind::Param(_)
                | HirExprKind::Global(_)
                | HirExprKind::SelfExpr
        )
    }

    /// `true` for a value built only of names, literals, arithmetic that cannot
    /// trap and plain integer width changes: evaluating it twice yields the same
    /// value and does no work a CSE would not fold.
    ///
    /// A checked narrowing traps, and a float or class cast is not index
    /// arithmetic; both are refused with every call and every memory read.
    pub fn is_repeatable_operand(&self) -> bool {
        if let HirExprKind::Cast(cast) = &self.kind {
            return matches!(cast.kind, CastKind::IntWidening | CastKind::IntTruncation)
                && cast.expr.is_repeatable_operand();
        }
        if let HirExprKind::ArithBinary(arith) = &self.kind {
            if arith.can_trap() {
                return false;
            }
        }
        // `Unary` needs no trap test: the only trapping integer operations are
        // `/` and `%`, covered above, while integer `-x` lowers to a
        // two's-complement `neg` and float `-x` to `fneg`, both total.
        self.trivial_leaf_children()
            .is_some_and(|children| children.into_iter().all(HirExpr::is_repeatable_operand))
    }
}

impl HirArithBinary {
    /// `true` for a `/` or `%` whose zero-divisor or overflow guard is still
    /// emitted: the operation itself can abort the program.
    ///
    /// Read off the stamped [`crate::DivFacts`], so a division a pass proved
    /// harmless is not refused. An unstamped one keeps both guards.
    pub fn can_trap(&self) -> bool {
        if !matches!(self.op, ArithOp::Div | ArithOp::Mod) {
            return false;
        }
        let guard = *self.div_facts().guard;
        guard.needs_zero_guard() || guard.needs_overflow_guard()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::{
        DivFacts, DivGuard, HirCastExpr, HirFieldExpr, HirNodeId, HirType, LocalId, PassId, Reason,
        Stamped, TypeId,
    };

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn local() -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(0)))
    }

    fn field_of(receiver: HirExpr) -> HirExpr {
        expr(HirExprKind::Field(HirFieldExpr::new(
            Box::new(receiver),
            1,
            TypeId::new(1),
        )))
    }

    fn cast(kind: CastKind, operand: HirExpr) -> HirExpr {
        expr(HirExprKind::Cast(HirCastExpr {
            expr: Box::new(operand),
            to: HirType::I32,
            kind,
            narrowing_fit: Default::default(),
            signedness: Default::default(),
        }))
    }

    fn arith(op: ArithOp, guard: DivGuard, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        let div = DivFacts {
            guard: Stamped::new(guard, PassId::DivGuard, Reason::ProvenPositiveDivisorRange),
            ..DivFacts::default()
        };
        expr(HirExprKind::ArithBinary(HirArithBinary {
            div: Some(Box::new(div)),
            signedness: Default::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            exactness: Default::default(),
        }))
    }

    #[test]
    fn test_is_binding_place_accepts_a_name_and_a_field_chain() {
        assert!(local().is_binding_place());
        assert!(field_of(field_of(local())).is_binding_place());
    }

    #[test]
    fn test_is_binding_place_refuses_a_cast_view_and_a_literal() {
        assert!(!cast(CastKind::SharedPayload, local()).is_binding_place());
        assert!(!field_of(cast(CastKind::SharedPayload, local())).is_binding_place());
        assert!(!expr(HirExprKind::IntLiteral(1)).is_binding_place());
    }

    #[test]
    fn test_is_repeatable_operand_accepts_wrapping_arithmetic_and_width_changes() {
        let sum = arith(ArithOp::Add, DivGuard::Checked, local(), local());
        assert!(cast(CastKind::IntTruncation, sum).is_repeatable_operand());
    }

    #[test]
    fn test_is_repeatable_operand_refuses_a_trap() {
        let division = arith(ArithOp::Div, DivGuard::Checked, local(), local());
        assert!(!division.is_repeatable_operand());
        assert!(!cast(CastKind::CheckedIntNarrowing, local()).is_repeatable_operand());
    }

    #[test]
    fn test_is_repeatable_operand_accepts_a_division_proven_harmless() {
        let division = arith(
            ArithOp::Div,
            DivGuard::ProvenPositiveDivisor,
            local(),
            local(),
        );
        assert!(division.is_repeatable_operand());
    }

    #[test]
    fn test_can_trap_follows_the_stamped_guard() {
        let trap = |op, guard| {
            let HirExprKind::ArithBinary(b) = arith(op, guard, local(), local()).kind else {
                panic!("the fixture builds an arithmetic node");
            };
            b.can_trap()
        };
        assert!(trap(ArithOp::Mod, DivGuard::Checked));
        assert!(!trap(ArithOp::Mod, DivGuard::ProvenPositiveDivisor));
        assert!(!trap(ArithOp::Add, DivGuard::Checked));
    }
}
