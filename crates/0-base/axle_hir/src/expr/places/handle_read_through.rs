//! The counted handle a value is read through: the one whose count keeps the value alive.
//!
//! ```text
//!  h.node               read through  h.node
//!  h.node.leaf.next     read through  h.node      giving its count back frees all of it
//!  n.leaf               read through  n
//!  h.plain.leaf         none: no count on the way
//! ```
//!
//! Entry invariant: the HIR is built. Exit invariant: none (pure classifier).

use crate::expr::{HirExpr, HirExprKind};

impl HirExpr {
    /// The handle nearest to this value, itself included, through casts.
    pub fn handle_read_through(&self) -> Option<&HirExpr> {
        let mut at = self.peel_casts();
        while !at.ty.is_strong_refcounted() {
            at = at.place_step()?.inner().peel_casts();
        }
        Some(at)
    }

    /// Mutable counterpart of [`Self::handle_read_through`], for a pass that names the
    /// handle.
    pub fn handle_read_through_mut(&mut self) -> Option<&mut HirExpr> {
        let is_cast = matches!(self.kind, HirExprKind::Cast(_));
        match self.ty.is_strong_refcounted() && !is_cast {
            true => Some(self),
            false => self.read_from_mut()?.handle_read_through_mut(),
        }
    }

    /// What this place is read out of, or what this cast sees under another type.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn read_from_mut(&mut self) -> Option<&mut HirExpr> {
        match &mut self.kind {
            HirExprKind::Field(read) | HirExprKind::SafeField(read) => Some(&mut read.receiver),
            HirExprKind::Index(read) => Some(&mut read.receiver),
            HirExprKind::TupleAccess { base, .. } => Some(base),
            HirExprKind::Cast(view) => Some(&mut view.expr),
            HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => Some(inner),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;

    use crate::expr::{HirExpr, HirExprKind, HirFieldExpr};

    /// The field that holds the handle.
    const NODE: FieldIndex = FieldIndex::new(1);
    /// A field of the object the handle counts.
    const LEAF: FieldIndex = FieldIndex::new(2);
    /// A field of that field's object.
    const NEXT: FieldIndex = FieldIndex::new(3);

    /// Stands for a handle that is no field.
    const NAME: FieldIndex = FieldIndex::new(u32::MAX);

    fn object() -> HirType {
        HirType::heap_owned_class(TypeId::new(1))
    }

    fn handle() -> HirType {
        HirType::HeapShared(Box::new(HirType::User(TypeId::new(1))))
    }

    fn local(ty: HirType) -> HirExpr {
        let read = HirExprKind::Local(LocalId::new(0));
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, read)
    }

    fn field(receiver: HirExpr, index: FieldIndex, ty: HirType) -> HirExpr {
        let read = HirFieldExpr::new(Box::new(receiver), index, TypeId::new(1));
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Field(read),
        )
    }

    /// The field the handle is read from, `NAME` for a handle a name holds. Both doors
    /// must find the same one.
    fn handle_behind(mut value: HirExpr) -> Option<FieldIndex> {
        let place = |handle: &HirExpr| {
            if let HirExprKind::Field(read) = &handle.kind {
                read.index
            } else {
                NAME
            }
        };
        let read = value.handle_read_through().map(place);
        let named = value.handle_read_through_mut().map(|handle| place(handle));
        assert_eq!(read, named);
        named
    }

    #[test]
    fn test_handle_read_through_is_the_field_however_deep_the_value_lies() {
        let node = || field(local(object()), NODE, handle());
        assert_eq!(handle_behind(node()), Some(NODE));
        let leaf = field(node(), LEAF, object());
        assert_eq!(handle_behind(leaf), Some(NODE));
        let next = field(field(node(), LEAF, object()), NEXT, object());
        assert_eq!(handle_behind(next), Some(NODE));
    }

    #[test]
    fn test_handle_read_through_is_the_nearest_of_two() {
        let outer = field(local(object()), NODE, handle());
        let inner = field(outer, NEXT, handle());
        assert_eq!(handle_behind(field(inner, LEAF, object())), Some(NEXT));
    }

    #[test]
    fn test_handle_read_through_may_be_null() {
        let maybe = field(local(object()), NODE, handle().or_null());
        assert_eq!(handle_behind(maybe), Some(NODE));
    }

    #[test]
    fn test_handle_read_through_may_be_a_name() {
        assert_eq!(handle_behind(local(handle())), Some(NAME));
        assert_eq!(
            handle_behind(field(local(handle()), LEAF, object())),
            Some(NAME)
        );
    }

    #[test]
    fn test_handle_read_through_plain_objects_is_none() {
        assert_eq!(handle_behind(field(local(object()), LEAF, object())), None);
    }
}
