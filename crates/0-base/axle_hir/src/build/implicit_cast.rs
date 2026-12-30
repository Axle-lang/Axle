//! The cast node an accepted implicit conversion becomes.
//!
//! Assignability says a value may enter a slot of another type; these methods
//! write the conversion down as a `Cast` node, so codegen converts where the
//! HIR says and needs no width backstop at any boundary. Every boundary that
//! accepts a conversion — an argument, a slot, a `return`, the arms of a join —
//! builds the node here, so two of them cannot materialise one pair two ways.
//!
//! Entry: a value assignability already accepted for `target`. Exit: the value
//! in place, wrapped when its type differs from the target, under a fresh id.

use std::mem;

use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use crate::expr::{HirCastExpr, HirExpr, HirExprKind};
use crate::program::NodeIdAllocator;

impl HirExpr {
    /// Wrap a numeric value in the cast that converts it to the numeric
    /// `target`. A no-op for matching types and for a non-numeric pair, which
    /// is either irrelevant here (a pointer, a class) or already refused.
    ///
    /// A literal shifted by a variable is retyped and not converted: its result
    /// has lost the bits a wider `target` would have kept
    /// ([`HirExpr::adopt_shifted_width`]).
    ///
    /// The kind is [`CastKind::between`]'s, the answer the explicit `as` site
    /// reads too.
    pub fn widen_into(&mut self, ids: &mut NodeIdAllocator, target: &HirType) {
        if self.ty == *target || !(self.ty.is_numeric() && target.is_numeric()) {
            return;
        }
        if self.adopt_shifted_width(target) {
            return;
        }
        let Some(kind) = CastKind::between(&self.ty, target) else {
            return;
        };
        self.wrap_in_cast(ids, target, kind);
    }

    /// Wrap a value entering a `T | null` in a [`CastKind::NullableWrap`]. A
    /// no-op when `target` is not nullable or the value already carries it.
    ///
    /// The inner expression keeps its own type, so a literal still lowers at
    /// its natural width and codegen materialises the nullable representation.
    /// Assignability confirmed the payload matches the inner type exactly, so
    /// the wrap never hides a width mismatch.
    pub fn lift_into_nullable(&mut self, ids: &mut NodeIdAllocator, target: &HirType) {
        if !matches!(target, HirType::Nullable(_)) || self.ty == *target {
            return;
        }
        self.wrap_in_cast(ids, target, CastKind::NullableWrap);
    }

    /// Read a `T | null` the caller knows is not null as its `T`
    /// ([`CastKind::NullableUnwrap`]). A no-op for a value that is not nullable.
    pub fn read_as_present(&mut self, ids: &mut NodeIdAllocator) {
        let HirType::Nullable(present) = &self.ty else {
            return;
        };
        let present = present.as_ref().clone();
        self.wrap_in_cast(ids, &present, CastKind::NullableUnwrap);
    }

    /// Replace `self` with a `kind` cast to `target` over the former `self`.
    ///
    /// The operand keeps its id and becomes the cast's child, so the cast takes
    /// a fresh one: two live nodes sharing an identity would serve each other's
    /// facts to every id-keyed table.
    fn wrap_in_cast(&mut self, ids: &mut NodeIdAllocator, target: &HirType, kind: CastKind) {
        let placeholder = HirExpr::error(self.id, self.span, self.ty.clone());
        let inner = mem::replace(self, placeholder);
        *self = HirExpr {
            id: ids.fresh(),
            span: inner.span,
            ty: target.clone(),
            kind: HirExprKind::Cast(HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(inner),
                to: target.clone(),
                kind,
                narrowing_fit: Default::default(),
            }),
        };
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;

    use super::*;

    /// The id the value under test carries before any wrap.
    const OPERAND_ID: HirNodeId = HirNodeId::new(7);
    /// Where the allocator starts, clear of [`OPERAND_ID`].
    const FIRST_FRESH_ID: u32 = 100;

    fn value(ty: HirType) -> HirExpr {
        HirExpr::new(OPERAND_ID, Span::dummy(), ty, HirExprKind::IntLiteral(1))
    }

    fn cast_of(expr: &HirExpr) -> &HirCastExpr {
        let HirExprKind::Cast(cast) = &expr.kind else {
            panic!("expected a cast, found {:?}", expr.kind);
        };
        cast
    }

    #[test]
    fn test_widen_into_wider_integer_wraps_under_a_fresh_id() {
        let mut expr = value(HirType::I32);
        let mut ids = NodeIdAllocator::new(FIRST_FRESH_ID);
        expr.widen_into(&mut ids, &HirType::I64);

        assert_eq!(expr.ty, HirType::I64);
        assert_ne!(expr.id, OPERAND_ID);
        let cast = cast_of(&expr);
        assert_eq!(cast.kind, CastKind::IntWidening);
        assert_eq!(cast.to, HirType::I64);
        assert_eq!(cast.expr.id, OPERAND_ID);
        assert_eq!(cast.expr.ty, HirType::I32);
    }

    #[test]
    fn test_widen_into_same_type_leaves_the_value_alone() {
        let mut expr = value(HirType::I32);
        let mut ids = NodeIdAllocator::new(FIRST_FRESH_ID);
        expr.widen_into(&mut ids, &HirType::I32);
        assert!(matches!(expr.kind, HirExprKind::IntLiteral(_)));
    }

    #[test]
    fn test_widen_into_non_numeric_target_leaves_the_value_alone() {
        let mut expr = value(HirType::I32);
        let mut ids = NodeIdAllocator::new(FIRST_FRESH_ID);
        expr.widen_into(&mut ids, &HirType::String);
        assert!(matches!(expr.kind, HirExprKind::IntLiteral(_)));
        assert_eq!(expr.ty, HirType::I32);
    }

    #[test]
    fn test_lift_into_nullable_wraps_and_keeps_the_payload_type() {
        let nullable = HirType::Nullable(Box::new(HirType::I32));
        let mut expr = value(HirType::I32);
        let mut ids = NodeIdAllocator::new(FIRST_FRESH_ID);
        expr.lift_into_nullable(&mut ids, &nullable);

        assert_eq!(expr.ty, nullable);
        let cast = cast_of(&expr);
        assert_eq!(cast.kind, CastKind::NullableWrap);
        assert_eq!(cast.expr.ty, HirType::I32);
    }

    #[test]
    fn test_read_as_present_undoes_the_lift() {
        let mut expr = value(HirType::I32);
        let mut ids = NodeIdAllocator::new(FIRST_FRESH_ID);
        expr.lift_into_nullable(&mut ids, &HirType::I32.or_null());
        expr.read_as_present(&mut ids);

        assert_eq!(expr.ty, HirType::I32);
        let unwrap = cast_of(&expr);
        assert_eq!(unwrap.kind, CastKind::NullableUnwrap);
        assert_eq!(cast_of(&unwrap.expr).kind, CastKind::NullableWrap);
        assert_ne!(expr.id, unwrap.expr.id);
    }

    #[test]
    fn test_read_as_present_leaves_a_value_that_is_never_null_alone() {
        let mut expr = value(HirType::I32);
        let mut ids = NodeIdAllocator::new(FIRST_FRESH_ID);
        expr.read_as_present(&mut ids);
        assert!(matches!(expr.kind, HirExprKind::IntLiteral(_)));
    }

    #[test]
    fn test_lift_into_nullable_plain_target_leaves_the_value_alone() {
        let mut expr = value(HirType::I32);
        let mut ids = NodeIdAllocator::new(FIRST_FRESH_ID);
        expr.lift_into_nullable(&mut ids, &HirType::I64);
        assert!(matches!(expr.kind, HirExprKind::IntLiteral(_)));
    }

    #[test]
    fn test_lift_into_nullable_already_nullable_value_is_not_wrapped_twice() {
        let nullable = HirType::Nullable(Box::new(HirType::I32));
        let mut expr = value(nullable.clone());
        let mut ids = NodeIdAllocator::new(FIRST_FRESH_ID);
        expr.lift_into_nullable(&mut ids, &nullable);
        assert!(matches!(expr.kind, HirExprKind::IntLiteral(_)));
    }
}
