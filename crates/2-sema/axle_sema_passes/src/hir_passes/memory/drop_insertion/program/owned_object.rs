//! Is this binding a single heap object this scope owns, and how is it
//! released?
//!
//! # Pipeline role
//!
//! One classification, read by three consumers that must not disagree: the
//! registration side (`walk::decl`, `own_params`) asks whether a binding owes a
//! release at all, and the emission side (`emit_dec`) asks the same question
//! plus the release shape. Split out so the answer has a single home — two
//! copies of "what counts as a drop-owned object" is a binding registered under
//! one reading and emitted under the other.
//!
//! # Two shapes, one budget
//!
//! A `HeapOwned<T>` names its concrete class, so codegen can emit that class's
//! destructor. A trait-typed value (`Trait`) is the same ownership with the
//! class erased: the object is a heap allocation this scope owns, but which
//! destructor runs is a runtime fact. It is released by dispatching on the
//! object's `__type_id` over the trait's declarers — [`OwnedObjectKind::Trait`]
//! carries the trait that names that declarer closure.
//!
//! # Entry / exit invariants
//!
//! Entry: `ty` is the binding's post-lowering `HirType`, so the allocation tier
//! is already decided, plus the program's trait ids (a `User(TypeId)` is a trait
//! or a class, and only the type table says which). Exit: `None` means this
//! shape is released by another path (refcounted, array, stack), never "owed
//! but unclassified".

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{PointerNullability, ReleaseShape};

use axle_hir::build::Release;

/// How a single heap object is released.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum OwnedObjectKind {
    /// A concrete class (or a non-class pointee): the class's destructor, when
    /// it has one, then the release of the allocation.
    Class,
    /// A `Trait` value: dispatch on the object's `__type_id` over the
    /// trait's declarer closure, running the concrete class's destructor
    /// (when it has one) then releasing the object.
    Trait(TypeId),
}

/// The release a trait-typed or `HeapOwned` binding owes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) struct OwnedObjectDrop {
    pub(in super::super) kind: OwnedObjectKind,
    /// The free is guarded by a null check: the `Nullable<…>` spelling, whose
    /// value may be the null `unshare` yields or a cleared slot.
    pub(in super::super) nullability: PointerNullability,
}

/// `true` for a binding whose scope-exit cleanup must tear down a single heap
/// object — a `HeapOwned<T>`, the `Nullable<HeapOwned<T>>` a `Shared` recovery
/// yields, or a trait-typed owned value.
pub(in super::super) fn is_drop_owned_object(
    ty: &HirType,
    is_trait: impl Fn(TypeId) -> bool,
) -> bool {
    owned_object_drop(ty, is_trait).is_some()
}

/// The release shape of a single-heap-object binding, or `None` when another
/// path owns it.
///
/// `is_trait` is the only program fact the type cannot supply: `User(id)` names
/// a value and a trait alike, and a trait needs the dispatch release. It must be
/// answered from the type table: `None` for a trait would have its object released
/// as a counted handle, which it is not.
pub(in super::super) fn owned_object_drop(
    ty: &HirType,
    is_trait: impl Fn(TypeId) -> bool,
) -> Option<OwnedObjectDrop> {
    match ty {
        HirType::HeapOwned(_) => Some(OwnedObjectKind::Class.never_null()),
        HirType::Nullable(inner) if matches!(inner.as_ref(), HirType::HeapOwned(_)) => {
            Some(OwnedObjectKind::Class.or_null())
        }
        HirType::TraitObject { trait_id, .. } => {
            Some(OwnedObjectKind::Trait(*trait_id).never_null())
        }
        HirType::User(id) if is_trait(*id) => Some(OwnedObjectKind::Trait(*id).never_null()),
        HirType::Nullable(inner) => match inner.as_ref() {
            HirType::TraitObject { trait_id, .. } => {
                Some(OwnedObjectKind::Trait(*trait_id).or_null())
            }
            HirType::User(id) if is_trait(*id) => Some(OwnedObjectKind::Trait(*id).or_null()),
            _ => None,
        },
        _ => None,
    }
}

impl OwnedObjectDrop {
    /// The release of the object a binding of type `ty` holds.
    ///
    /// Its class is named whether or not it has a destructor: codegen picks the free that
    /// matches the allocation by it.
    pub(in super::super) fn release_of(self, ty: &HirType) -> Release {
        match self.kind {
            OwnedObjectKind::Class => Release::Owned(ReleaseShape::Object(ty.peel_class_id())),
            OwnedObjectKind::Trait(trait_id) => Release::TraitObject(trait_id),
        }
    }
}

impl OwnedObjectKind {
    fn never_null(self) -> OwnedObjectDrop {
        OwnedObjectDrop {
            kind: self,
            nullability: PointerNullability::NonNull,
        }
    }

    fn or_null(self) -> OwnedObjectDrop {
        OwnedObjectDrop {
            kind: self,
            nullability: PointerNullability::MaybeNull,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRAIT: TypeId = TypeId::new(7);
    const CLASS: TypeId = TypeId::new(9);

    fn is_trait(id: TypeId) -> bool {
        id == TRAIT
    }

    #[test]
    fn test_owned_object_drop_heap_owned_is_a_class_release() {
        let ty = HirType::HeapOwned(Box::new(HirType::User(CLASS)));
        assert_eq!(
            owned_object_drop(&ty, is_trait).map(|d| d.kind),
            Some(OwnedObjectKind::Class)
        );
    }

    #[test]
    fn test_owned_object_drop_trait_value_dispatches_on_the_trait() {
        let ty = HirType::User(TRAIT);
        let drop = owned_object_drop(&ty, is_trait).expect("a trait value is owned");
        assert_eq!(drop.kind, OwnedObjectKind::Trait(TRAIT));
        assert_eq!(drop.nullability, PointerNullability::NonNull);

        let applied = HirType::TraitObject {
            trait_id: TRAIT,
            args: Vec::new(),
        };
        assert_eq!(
            owned_object_drop(&applied, is_trait).map(|d| d.kind),
            Some(OwnedObjectKind::Trait(TRAIT))
        );
    }

    #[test]
    fn test_owned_object_drop_class_reference_is_not_owned() {
        // A bare `User(class)` is not a heap object this pass releases: the
        // class value is a borrow the caller owns, released by the allocation's
        // own teardown.
        let ty = HirType::User(CLASS);
        assert_eq!(owned_object_drop(&ty, is_trait), None);
    }

    #[test]
    fn test_owned_object_drop_nullable_trait_keeps_the_null_guard() {
        let ty = HirType::Nullable(Box::new(HirType::User(TRAIT)));
        let drop = owned_object_drop(&ty, is_trait).expect("a nullable trait value is owned");
        assert_eq!(drop.kind, OwnedObjectKind::Trait(TRAIT));
        assert_eq!(drop.nullability, PointerNullability::MaybeNull);
    }
}
