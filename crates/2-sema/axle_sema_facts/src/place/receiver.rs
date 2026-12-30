//! The **shallow** root of a receiver, and the field that hangs off it: the key a
//! place is addressed by.
//!
//! # Not [`axle_hir::expr::HirExpr::root_binding`]
//!
//! [`Binding`](axle_hir::expr::Binding) answers *which slot does this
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

use axle_hir_core::ids::LocalId;
use axle_hir_core::positions::FieldIndex;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

/// What a field hangs off, when that is a simple place — enough to match a field READ
/// (`let b = self.f`) against a later field STORE (`self.f = …`) of the same
/// field within one function.
///
/// A complex receiver (`a.b.f`) has no root and is not tracked: the caller then
/// declines whatever it was going to conclude, which is the conservative
/// direction on both sides.
#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug, PartialOrd, Ord)]
pub enum FieldHolder {
    /// The method's `self` receiver.
    SelfRecv,
    /// A bare local receiver.
    Local(LocalId),
}

impl FieldHolder {
    /// The root `receiver` is, over the wrapper set
    /// [`HirExpr::peel_transparent`] defines — so a read key and the store key it
    /// must match cannot disagree on what counts as a wrapper.
    pub fn of(receiver: &HirExpr) -> Option<Self> {
        match &receiver.peel_transparent().kind {
            HirExprKind::SelfExpr => Some(Self::SelfRecv),
            HirExprKind::Local(id) => Some(Self::Local(*id)),
            _ => None,
        }
    }
}

/// One field of a receiver with a root: `self.f`, `x.f`.
#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug)]
pub struct RootedField {
    /// What the field hangs off.
    pub holder: FieldHolder,
    /// Flattened field index.
    pub index: FieldIndex,
}

impl RootedField {
    /// The field `value` reads, through its wrappers. `None` for an element
    /// projection (`arr[i]`) or a complex receiver.
    pub fn read_by(value: &HirExpr) -> Option<Self> {
        match &value.peel_transparent().kind {
            HirExprKind::Field(read) => Some(Self {
                holder: FieldHolder::of(&read.receiver)?,
                index: read.index,
            }),
            _ => None,
        }
    }

    /// The field a store into `target` writes, equal to [`Self::read_by`] of the
    /// read it displaces.
    pub fn stored_by(target: &HirLValue) -> Option<Self> {
        match target {
            HirLValue::Field {
                receiver, index, ..
            } => Some(Self {
                holder: FieldHolder::of(receiver)?,
                index: *index,
            }),
            _ => None,
        }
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
            FieldIndex::new(index),
            TypeId::new(1),
        )))
    }

    fn field_store(index: u32) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(self_expr()),
            index: FieldIndex::new(index),
            origin: TypeId::new(1),
            bytes: AccessBytes::default(),
        }
    }

    #[test]
    fn test_receiver_root_reads_self_and_a_local() {
        assert_eq!(FieldHolder::of(&self_expr()), Some(FieldHolder::SelfRecv));
        assert_eq!(
            FieldHolder::of(&local_read(4)),
            Some(FieldHolder::Local(LocalId::new(4)))
        );
    }

    /// A read and the store it must match resolve to one key — the whole point
    /// of the two doors sharing [`FieldHolder::of`].
    #[test]
    fn test_read_and_store_of_one_field_agree_on_the_key() {
        let field = Some(RootedField {
            holder: FieldHolder::SelfRecv,
            index: FieldIndex::new(2),
        });
        assert_eq!(RootedField::read_by(&field_of(self_expr(), 2)), field);
        assert_eq!(RootedField::stored_by(&field_store(2)), field);
    }

    /// A complex receiver has no root, so both halves decline rather than
    /// inventing a key for a place it is not.
    #[test]
    fn test_a_nested_receiver_has_no_root() {
        let nested = field_of(field_of(self_expr(), 1), 2);
        assert_eq!(RootedField::read_by(&nested), None);
    }

    /// Two different fields of one receiver are two keys — without this the
    /// test above would pass on a resolver that collapsed everything.
    #[test]
    fn test_two_fields_of_one_receiver_are_two_keys() {
        let a = field_of(local_read(1), 0);
        let b = field_of(local_read(1), 1);
        assert_ne!(RootedField::read_by(&a), RootedField::read_by(&b));
    }
}
