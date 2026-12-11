//! The **shallow** root of a receiver, and the `(root, field)` key a place is
//! addressed by.
//!
//! # Not [`axle_hir::expr::HirExpr::root_binding`]
//!
//! [`RootBinding`](axle_hir::expr::RootBinding) answers *which slot does this
//! chain ultimately write through*, and descends `Deref` / `AddrOf` to find it.
//!
//! This module answers a different question — *which receiver is this field
//! projection sitting on* — and deliberately does not descend an indirection:
//! `self` is a root here, and `(*p).f` is not the same place as `p.f`. A key
//! that descended would match a read against a store through a different
//! pointer.
//!
//! # Why it is shared
//!
//! Two questions address a field's storage by this key and must not disagree
//! about what a receiver is. `drop_insertion` matches a field READ parked in a
//! local (`let b = self.f`) against a later STORE to the same field, so the
//! local and the container do not both release the storage; and it addresses
//! the value that STORE displaces.
//!
//! One key, one answer: the day the two differed, one would see two places
//! where the other saw one, and the storage would get two releases or none.

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

/// Root of a simple place expression — enough to match a field READ
/// (`let b = self.f`) against a later field STORE (`self.f = …`) of the same
/// field within one function.
///
/// A complex receiver (`a.b.f`) has no root and is not tracked: the caller then
/// declines whatever it was going to conclude, which is the conservative
/// direction on both sides.
#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug, PartialOrd, Ord)]
pub enum PlaceRoot {
    /// The method's `self` receiver.
    SelfRecv,
    /// A bare local / parameter receiver.
    Local(u32),
}

/// The root of a receiver place, over the wrapper set
/// [`HirExpr::peel_transparent`] defines — so a read key and the store key it
/// must match cannot disagree on what counts as a wrapper.
pub fn receiver_root(expr: &HirExpr) -> Option<PlaceRoot> {
    match &expr.peel_transparent().kind {
        HirExprKind::SelfExpr => Some(PlaceRoot::SelfRecv),
        HirExprKind::Local(id) => Some(PlaceRoot::Local(id.0)),
        _ => None,
    }
}

/// The `(receiver-root, field-index)` key of a field-projection READ
/// (`self.f`, `local.f`), peeling wrappers. `None` for an element projection
/// (`arr[i]`) or a complex receiver.
pub fn projection_field_key(init: &HirExpr) -> Option<(PlaceRoot, u32)> {
    match &init.peel_transparent().kind {
        HirExprKind::Field(fe) => Some((receiver_root(&fe.receiver)?, fe.index)),
        _ => None,
    }
}

/// The `(receiver-root, field-index)` key of a field STORE, matching
/// [`projection_field_key`] of the corresponding read.
pub fn lvalue_field_key(lv: &HirLValue) -> Option<(PlaceRoot, u32)> {
    match lv {
        HirLValue::Field {
            receiver, index, ..
        } => Some((receiver_root(receiver)?, *index)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::AccessBytes;

    use axle_hir::expr::HirFieldExpr;

    use super::*;

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(1), Span::dummy(), HirType::I64, kind)
    }

    fn self_expr() -> HirExpr {
        node(HirExprKind::SelfExpr)
    }

    fn local_read(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    fn field_of(receiver: HirExpr, index: u32) -> HirExpr {
        node(HirExprKind::Field(HirFieldExpr::new(
            Box::new(receiver),
            index,
            TypeId::new(1),
        )))
    }

    fn field_store(index: u32) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(self_expr()),
            index,
            origin: TypeId::new(1),
            bytes: AccessBytes::default(),
        }
    }

    #[test]
    fn test_receiver_root_reads_self_and_a_local() {
        assert_eq!(receiver_root(&self_expr()), Some(PlaceRoot::SelfRecv));
        assert_eq!(receiver_root(&local_read(4)), Some(PlaceRoot::Local(4)));
    }

    /// A read and the store it must match resolve to one key — the whole point
    /// of the two helpers sharing `receiver_root`.
    #[test]
    fn test_read_and_store_of_one_field_agree_on_the_key() {
        assert_eq!(
            projection_field_key(&field_of(self_expr(), 2)),
            Some((PlaceRoot::SelfRecv, 2))
        );
        assert_eq!(
            lvalue_field_key(&field_store(2)),
            Some((PlaceRoot::SelfRecv, 2))
        );
    }

    /// A complex receiver has no root, so both halves decline rather than
    /// inventing a key for a place it is not.
    #[test]
    fn test_a_nested_receiver_has_no_root() {
        let nested = field_of(field_of(self_expr(), 1), 2);
        assert_eq!(projection_field_key(&nested), None);
    }

    /// Two different fields of one receiver are two keys — without this the
    /// test above would pass on a resolver that collapsed everything.
    #[test]
    fn test_two_fields_of_one_receiver_are_two_keys() {
        let a = field_of(local_read(1), 0);
        let b = field_of(local_read(1), 1);
        assert_ne!(projection_field_key(&a), projection_field_key(&b));
    }
}
