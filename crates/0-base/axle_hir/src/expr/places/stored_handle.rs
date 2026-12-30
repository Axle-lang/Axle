//! The counted handle a value is read through, when that handle stands in a place
//! somebody else can write.
//!
//! ```text
//!  h.node               read through  h.node
//!  h.node.leaf.next     read through  h.node      storing into `h.node` frees all of it
//!  n, n.leaf            none: the name `n` keeps the count it was given
//! ```
//!
//! Entry invariant: the HIR is built. Exit invariant: none (pure classifier).

use crate::expr::{HirExpr, HirExprKind};

impl HirExpr {
    /// The handle nearest to this value, through casts, for a pass that names it.
    pub fn stored_handle_mut(&mut self) -> Option<&mut HirExpr> {
        match self.is_a_stored_handle() {
            true => Some(self),
            false => self.read_from_mut()?.stored_handle_mut(),
        }
    }

    /// Whether [`Self::stored_handle_mut`] answers with a handle.
    pub fn is_read_through_a_stored_handle(&self) -> bool {
        let mut at = self.peel_casts();
        while let Some(step) = at.place_step() {
            if at.is_a_stored_handle() {
                return true;
            }
            at = step.inner().peel_casts();
        }
        false
    }

    /// Whether this reads a counted handle out of a field, an element or a part of a
    /// tuple.
    fn is_a_stored_handle(&self) -> bool {
        self.ty.is_strong_refcounted() && self.place_step().is_some()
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

    /// The field the named handle reads. Both doors must agree that there is one.
    fn handle_behind(mut value: HirExpr) -> Option<FieldIndex> {
        let promised = value.is_read_through_a_stored_handle();
        let found = value.stored_handle_mut().map(|found| {
            let HirExprKind::Field(read) = &found.kind else {
                panic!("a field holds the handle");
            };
            read.index
        });
        assert_eq!(promised, found.is_some());
        found
    }

    #[test]
    fn test_stored_handle_is_the_field_however_deep_the_value_lies() {
        let node = || field(local(object()), NODE, handle());
        assert_eq!(handle_behind(node()), Some(NODE));
        let leaf = field(node(), LEAF, object());
        assert_eq!(handle_behind(leaf), Some(NODE));
        let next = field(field(node(), LEAF, object()), NEXT, object());
        assert_eq!(handle_behind(next), Some(NODE));
    }

    #[test]
    fn test_stored_handle_is_the_nearest_of_two() {
        let outer = field(local(object()), NODE, handle());
        let inner = field(outer, NEXT, handle());
        assert_eq!(handle_behind(field(inner, LEAF, object())), Some(NEXT));
    }

    #[test]
    fn test_stored_handle_may_be_null() {
        let maybe = field(local(object()), NODE, handle().or_null());
        assert_eq!(handle_behind(maybe), Some(NODE));
    }

    #[test]
    fn test_stored_handle_of_a_name_or_of_plain_objects_is_none() {
        assert_eq!(handle_behind(local(handle())), None);
        assert_eq!(handle_behind(field(local(handle()), LEAF, object())), None);
        assert_eq!(handle_behind(field(local(object()), LEAF, object())), None);
    }
}
