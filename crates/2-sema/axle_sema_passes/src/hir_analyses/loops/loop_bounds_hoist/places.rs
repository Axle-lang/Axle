//! The places the hoist follows an array and a bound by.
//!
//! An array is named by the [`Place`] it is read from: a bare binding, or a field
//! reached through any chain of fields (`self.data`, `obj.field`,
//! `rows.luma.samples`). Its length is then stable across a call-free loop and
//! readable at the preheader. Anything else (an index, a call result, a **shared**
//! object anywhere in the chain) has no name here, so the access keeps its guard.
//!
//! What a body writes is asked in the terms of [`Mutated`](super::writes::Mutated).

use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::query::place::Place;

use crate::hir_analyses::nonneg_facts::literal_proves_nonneg;

/// The place an **array-typed** expression reads.
pub(super) fn array_place(expr: &HirExpr) -> Option<Place> {
    match expr.ty.is_array() {
        true => stable_place(expr),
        false => None,
    }
}

/// The place `expr` reads, when no other thread can store to it.
///
/// A **shared / weak** object (`HeapShared` / `HeapWeak`) is refused at every level of
/// the chain: another thread holding the same reference could reassign the field
/// concurrently. An unsynchronised concurrent mutation is already a data race; keeping
/// the guard avoids relying on that for soundness at all.
pub(super) fn stable_place(expr: &HirExpr) -> Option<Place> {
    Place::read_through(expr, |object| {
        !matches!(object.ty, HirType::HeapShared(_) | HirType::HeapWeak(_))
    })
}

/// The non-negative literal an expression evaluates to, seeing through a
/// value-preserving `IntWidening` cast (`0 as i64` is still `0`). `None`
/// when the expression is not a literal `>= 0`. A truncating cast is NOT
/// peeled: `129 as i8` is `-127`, unreadable from the pre-cast literal.
pub(crate) fn nonneg_literal(expr: &HirExpr) -> Option<i128> {
    match &expr.kind {
        // The widening peel is this caller's own premise — a value-preserving
        // cast — applied *before* the question. The question itself goes to the
        // one reader, so "is this literal >= 0" has a single answer in sema.
        HirExprKind::Cast(c) if matches!(c.kind, CastKind::IntWidening) => nonneg_literal(&c.expr),
        _ => literal_proves_nonneg(expr),
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::ArraySize;

    use axle_hir::expr::{HirCastExpr, HirFieldExpr};

    use super::*;

    const BASE: LocalId = LocalId::new(3);

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn cast(inner: HirExpr, to: HirType, kind: CastKind) -> HirExpr {
        expr(
            to.clone(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(inner),
                to,
                kind,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
        )
    }

    fn ints() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    }

    fn field_of(receiver: HirExpr, ty: HirType) -> HirExpr {
        let read = HirFieldExpr::new(Box::new(receiver), FieldIndex::new(0), TypeId::new(1));
        expr(ty, HirExprKind::Field(read))
    }

    /// A non-negative literal read through a widening keeps its value; a
    /// truncation of a literal is read from the truncated value, not the literal.
    #[test]
    fn test_nonneg_literal_sees_through_a_widening_but_not_a_truncation() {
        let literal = expr(HirType::I32, HirExprKind::IntLiteral(5));
        let widened = cast(literal.clone(), HirType::I64, CastKind::IntWidening);
        assert_eq!(nonneg_literal(&widened), Some(5));
        let wrapped = cast(
            expr(HirType::I32, HirExprKind::IntLiteral(129)),
            HirType::I8,
            CastKind::IntTruncation,
        );
        assert_eq!(nonneg_literal(&wrapped), None);
    }

    /// Only an array-typed place is an array candidate: a scalar local with the
    /// same binding is not one.
    #[test]
    fn test_array_place_of_a_scalar_local_is_none() {
        let named = |ty| expr(ty, HirExprKind::Local(BASE));
        assert_eq!(array_place(&named(HirType::I32)), None);
        let place = array_place(&named(ints())).expect("an array local is a candidate");
        assert_eq!(place.root_local(), Some(BASE));
    }

    /// A shared object is refused as the holder of the array and as the holder of
    /// its holder; the handle itself, read bare, is a place.
    #[test]
    fn test_stable_place_refuses_a_shared_object_at_every_level() {
        let owned = HirType::heap_owned_class(TypeId::new(1));
        let shared = HirType::HeapShared(Box::new(owned.clone()));
        let handle = || expr(shared.clone(), HirExprKind::Local(BASE));
        let direct = field_of(handle(), ints());
        let nested = field_of(field_of(handle(), owned.clone()), ints());
        let unshared = field_of(expr(owned, HirExprKind::Local(BASE)), ints());
        assert_eq!(array_place(&direct), None);
        assert_eq!(array_place(&nested), None);
        assert!(array_place(&unshared).is_some());
        assert!(stable_place(&handle()).is_some());
    }
}
