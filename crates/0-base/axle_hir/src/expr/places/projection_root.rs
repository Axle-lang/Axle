//! Where a projection starts and what it names: whether a field chain is read
//! out of a refcounted block, and whether an element access names a slot that
//! can be addressed twice.

use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind, HirIndexExpr, PlaceStep};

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
    /// address is spelled again: the array is a bare local or parameter and the
    /// index a literal or a bare local or parameter.
    ///
    /// A statement that releases such a slot can follow it with a store that
    /// empties it, without evaluating anything twice. Any other spelling
    /// (`make()[i]`, `a[next()]`) would run a side effect a second time, so it
    /// is left to the caller to treat as an access it cannot clear.
    pub fn names_a_stable_slot(&self) -> bool {
        let stable_array = matches!(
            self.receiver.kind,
            HirExprKind::Local(_) | HirExprKind::Param(_)
        );
        let stable_index = matches!(
            self.idx.kind,
            HirExprKind::IntLiteral(_) | HirExprKind::Local(_) | HirExprKind::Param(_)
        );
        stable_array && stable_index
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::verdict::{AccessBytes, LoadAbiAttrs};

    use crate::expr::HirFieldExpr;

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
            index: 0,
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
}
