//! Where a projection starts and what it names: whether a field chain is read
//! out of a refcounted block, and whether an element access names a slot that
//! can be addressed twice.

use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind, HirIndexExpr, PlaceRef, PlaceStep};

impl HirExpr {
    /// `true` when `self` is a field-and-element chain (`a.b.c`, `a.b[i]`) and some
    /// field link of it is read out of a `Shared<T>` or `Weak<T>` payload, a null
    /// one included.
    ///
    /// Such a field belongs to a block every other handle also reaches, and the
    /// block's own teardown releases it when the last strong reference leaves:
    /// a release written through one handle is a second release. Bare values
    /// answer `false` — the question is about projections, not about the
    /// refcounted handle itself.
    pub fn is_projected_out_of_refcounted(&self) -> bool {
        for step in self.place_steps() {
            match step {
                // `handle?.field` reads the block `handle.field` reads.
                PlaceStep::Field(field) | PlaceStep::SafeField(field) => {
                    if matches!(
                        field.receiver.ty.peel_nullable(),
                        HirType::HeapShared(_) | HirType::HeapWeak(_)
                    ) {
                        return true;
                    }
                }
                // An element of a field is still read out of the block the field
                // lives in.
                PlaceStep::Index(_) => {}
                PlaceStep::TupleElement(_) | PlaceStep::Deref(_) | PlaceStep::AddrOf(_) => {
                    return false
                }
            }
        }
        false
    }
}

impl HirIndexExpr {
    /// `true` when the access names a slot that stays the same slot if its
    /// address is spelled again: the array is a bare local or parameter, or a
    /// field of one or of `self`, and the index a value of names and literals
    /// that evaluating again changes nothing about (`a[n + 1]`).
    ///
    /// A statement that releases such a slot can follow it with a store that
    /// empties it, without evaluating anything twice. Any other spelling
    /// (`make()[i]`, `a[next()]`) would run a side effect a second time, so it
    /// is left to the caller to treat as an access it cannot clear.
    /// [`Self::can_be_emptied`] says which of them a name makes clearable.
    pub fn names_a_stable_slot(&self) -> bool {
        self.names_a_stable_array() && self.idx.is_repeatable_operand()
    }

    /// `true` when the slot can be emptied after its object is taken out, its index
    /// being worked out once ahead of the array: spelling the array again reaches the
    /// same one, and the index does not give the array's name another.
    pub fn can_be_emptied(&self) -> bool {
        self.names_a_stable_array() && !self.idx.binding_writes().is_read_by(&self.receiver)
    }

    /// The array half of [`Self::names_a_stable_slot`]: spelling the array again
    /// reaches the same one, whatever the index is.
    fn names_a_stable_array(&self) -> bool {
        let array_of_a_field = match self.receiver.as_place() {
            Some(PlaceRef::Field(field)) => field.receiver.is_pure_leaf(),
            Some(_) | None => false,
        };
        array_of_a_field || self.names_a_slot_of_a_binding()
    }

    /// `true` when the array indexed is a bare local or parameter, which a body
    /// releases on its own; a field's array is its holder's to release.
    pub fn names_a_slot_of_a_binding(&self) -> bool {
        self.receiver.reads_local().is_some() || self.receiver.reads_param().is_some()
    }
}

impl HirExpr {
    /// The element access this expression is, to be rewritten in place.
    pub fn as_index_mut(&mut self) -> Option<&mut HirIndexExpr> {
        // Any other kind is not an element access.
        #[allow(clippy::wildcard_enum_match_arm)]
        match &mut self.kind {
            HirExprKind::Index(slot) => Some(slot),
            _ => None,
        }
    }

    /// `true` when a `drop` of this place empties it: a field of `self` or of a
    /// local, or a slot [`HirIndexExpr::can_be_emptied`] accepts.
    ///
    /// The holder of such a place keeps everything else it holds, and its own
    /// teardown skips the null left there.
    pub fn is_emptied_by_a_drop(&self) -> bool {
        match self.as_place() {
            Some(PlaceRef::Field(field)) => {
                let holder = field.receiver.peel_transparent();
                matches!(holder.kind, HirExprKind::SelfExpr) || holder.reads_local().is_some()
            }
            Some(PlaceRef::Index(slot)) => slot.can_be_emptied(),
            Some(_) | None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::ArraySize;
    use axle_hir_core::verdict::{AccessBytes, LoadAbiAttrs};

    use crate::expr::{HirArithBinary, HirAssignExpr, HirFieldExpr, HirLValue};

    use super::*;

    const PAYLOAD_CLASS: TypeId = TypeId::new(1);
    const HANDLE: LocalId = LocalId::new(0);

    fn node(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn nullable_shared_handle() -> HirExpr {
        let shared = HirType::HeapShared(Box::new(HirType::User(PAYLOAD_CLASS)));
        node(
            HirExprKind::Local(HANDLE),
            HirType::Nullable(Box::new(shared)),
        )
    }

    fn field_read(receiver: HirExpr) -> HirFieldExpr {
        HirFieldExpr {
            receiver: Box::new(receiver),
            index: FieldIndex::new(0),
            origin: PAYLOAD_CLASS,
            load_attrs: LoadAbiAttrs::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }
    }

    #[test]
    fn test_is_projected_out_of_refcounted_field_of_a_shared_handle_is_projected() {
        let read = node(
            HirExprKind::Field(field_read(nullable_shared_handle())),
            HirType::String,
        );
        assert!(read.is_projected_out_of_refcounted());
    }

    /// `handle?.field` reads the same block `handle.field` does.
    #[test]
    fn test_is_projected_out_of_refcounted_safe_field_of_a_shared_handle_is_projected() {
        let read = node(
            HirExprKind::SafeField(field_read(nullable_shared_handle())),
            HirType::Nullable(Box::new(HirType::String)),
        );
        assert!(read.is_projected_out_of_refcounted());
    }

    #[test]
    fn test_is_projected_out_of_refcounted_bare_handle_is_not_a_projection() {
        assert!(!nullable_shared_handle().is_projected_out_of_refcounted());
    }

    fn array_ty() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::User(PAYLOAD_CLASS)),
            size: ArraySize::Dynamic,
        }
    }

    fn slot_of(receiver: HirExpr, idx: HirExprKind) -> HirIndexExpr {
        HirIndexExpr {
            receiver: Box::new(receiver),
            idx: Box::new(node(idx, HirType::I64)),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: AccessBytes::default(),
        }
    }

    fn field_of(receiver: HirExpr) -> HirExpr {
        node(HirExprKind::Field(field_read(receiver)), array_ty())
    }

    fn object(kind: HirExprKind) -> HirExpr {
        node(kind, HirType::User(PAYLOAD_CLASS))
    }

    /// A binding that addresses the same place each time it is spelled.
    fn bindings() -> [HirExprKind; 2] {
        [
            HirExprKind::Local(HANDLE),
            HirExprKind::Param(ParamId::new(0)),
        ]
    }

    #[test]
    fn test_names_a_stable_slot_of_a_binding_at_every_fixed_index() {
        let indices = bindings().into_iter().chain([HirExprKind::IntLiteral(1)]);
        for idx in indices {
            for array in bindings() {
                let slot = slot_of(node(array, array_ty()), idx.clone());
                assert!(slot.names_a_stable_slot());
                assert!(slot.names_a_slot_of_a_binding());
            }
        }
    }

    #[test]
    fn test_names_a_stable_slot_of_a_field_of_self_or_of_a_binding() {
        let holders = bindings().into_iter().chain([HirExprKind::SelfExpr]);
        for holder in holders {
            let slot = slot_of(field_of(object(holder)), HirExprKind::IntLiteral(0));
            assert!(slot.names_a_stable_slot());
            assert!(!slot.names_a_slot_of_a_binding(), "the holder owns it");
        }
    }

    #[test]
    fn test_is_emptied_by_a_drop_a_field_of_self_or_of_a_local() {
        for holder in [HirExprKind::SelfExpr, HirExprKind::Local(HANDLE)] {
            assert!(field_of(object(holder)).is_emptied_by_a_drop());
        }
    }

    #[test]
    fn test_is_emptied_by_a_drop_a_slot_of_a_field() {
        let slot = slot_of(
            field_of(object(HirExprKind::Local(HANDLE))),
            HirExprKind::IntLiteral(0),
        );
        assert!(object(HirExprKind::Index(slot)).is_emptied_by_a_drop());
    }

    /// An index read from memory is worked out once, into a name.
    #[test]
    fn test_can_be_emptied_a_slot_whose_index_has_to_be_named() {
        let computed = field_of(object(HirExprKind::SelfExpr)).kind;
        let slot = slot_of(node(HirExprKind::Local(HANDLE), array_ty()), computed);
        assert!(slot.can_be_emptied());
        assert!(!slot.names_a_stable_slot());
    }

    #[test]
    fn test_can_be_emptied_refuses_an_index_that_replaces_the_array() {
        let replaces = HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(HANDLE),
            value: Box::new(node(HirExprKind::NullLiteral, array_ty())),
        });
        let slot = slot_of(node(HirExprKind::Local(HANDLE), array_ty()), replaces);
        assert!(!slot.can_be_emptied());
    }

    #[test]
    fn test_is_emptied_by_a_drop_refuses_a_place_no_store_empties() {
        let deep = field_of(field_of(object(HirExprKind::SelfExpr)));
        let slot = slot_of(deep.clone(), HirExprKind::IntLiteral(0));
        for place in [
            deep,
            object(HirExprKind::Index(slot)),
            object(HirExprKind::Local(HANDLE)),
        ] {
            assert!(!place.is_emptied_by_a_drop());
        }
    }

    #[test]
    fn test_names_a_stable_slot_refuses_a_field_of_a_field() {
        let inner = field_of(object(HirExprKind::SelfExpr));
        let slot = slot_of(field_of(inner), HirExprKind::IntLiteral(0));
        assert!(!slot.names_a_stable_slot());
    }

    #[test]
    fn test_names_a_stable_slot_of_an_index_computed_from_names() {
        let next = HirExprKind::ArithBinary(HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(node(HirExprKind::Local(HANDLE), HirType::I64)),
            rhs: Box::new(node(HirExprKind::IntLiteral(1), HirType::I64)),
            unified_ty: HirType::I64,
            signedness: Default::default(),
            div: None,
            exactness: Default::default(),
        });
        let array = node(HirExprKind::Local(HANDLE), array_ty());
        assert!(slot_of(array, next).names_a_stable_slot());
    }

    /// A field can be written between the two spellings.
    #[test]
    fn test_names_a_stable_slot_refuses_an_index_read_from_memory() {
        let computed = field_of(object(HirExprKind::SelfExpr)).kind;
        for array in [
            node(HirExprKind::Local(HANDLE), array_ty()),
            field_of(object(HirExprKind::SelfExpr)),
        ] {
            assert!(!slot_of(array, computed.clone()).names_a_stable_slot());
        }
    }
}
