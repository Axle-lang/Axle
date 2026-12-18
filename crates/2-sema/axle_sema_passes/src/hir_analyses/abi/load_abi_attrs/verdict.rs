//! What the load-attribute walk concludes about one pointer load.
//!
//! Entry: the type a field load materialises, or a local binding's type and
//! nullability proof. Exit: a [`LoadVerdict`] or a [`BindingVerdict`]. The stamp
//! is written from the verdict and the journal line is filed from the same
//! value, so the two cannot disagree about a load.
//!
//! A load that does not materialise a pointer wrapper is not a candidate: it has
//! no `!nonnull` to earn, and its verdict is `None`.

use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::PointerNullability;

/// Whether a load reads a slot a constructed object holds, or the slot as it is.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlotRead {
    /// An ordinary read of a field of a constructed object.
    #[default]
    Constructed,
    /// The read a teardown or refcount statement makes, which may see the zero a
    /// fresh instance carries.
    Raw,
}

/// What `!dereferenceable` says about a non-null load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Dereferenceable {
    /// The pointee is a live object of this class, whose size is known.
    Class(TypeId),
    /// A weak handle: the payload may already be freed.
    WeakPayload,
    /// The pointee is no class with a resolvable layout.
    NoClassLayout,
}

impl Dereferenceable {
    /// What `ty`, a non-null pointer wrapper, promises about its pointee.
    fn of(ty: &HirType) -> Self {
        match ty {
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _) => match ty.peel_class_id() {
                Some(class) => Dereferenceable::Class(class),
                None => Dereferenceable::NoClassLayout,
            },
            HirType::HeapWeak(_) => Dereferenceable::WeakPayload,
            _ => Dereferenceable::NoClassLayout,
        }
    }
}

/// The conclusion about one field load of a pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LoadVerdict {
    /// The load is non-null, with the dereferenceable claim it earns.
    NonNull(Dereferenceable),
    /// The loaded slot is declared nullable.
    MayBeNull,
    /// The load reads the slot as it is.
    ReadsRawSlot,
}

impl LoadVerdict {
    /// The verdict for a load that materialises `ty` from a `slot`, or `None`
    /// when the load is no pointer's.
    pub(super) fn of(ty: &HirType, slot: SlotRead) -> Option<Self> {
        let nullable_pointer = matches!(ty, HirType::Nullable(inner) if inner.is_nonnull_pointer());
        let pointer = ty.is_nonnull_pointer();
        match slot {
            SlotRead::Raw => (pointer || nullable_pointer).then_some(LoadVerdict::ReadsRawSlot),
            SlotRead::Constructed => match (pointer, nullable_pointer) {
                (true, _) => Some(LoadVerdict::NonNull(Dereferenceable::of(ty))),
                (false, true) => Some(LoadVerdict::MayBeNull),
                (false, false) => None,
            },
        }
    }

    /// `true` when the load is stamped `!nonnull`.
    pub(super) fn is_nonnull(self) -> bool {
        matches!(self, LoadVerdict::NonNull(_))
    }

    /// The class stamped for `!dereferenceable`, when the load earns one.
    pub(super) fn dereferenceable_class(self) -> Option<TypeId> {
        match self {
            LoadVerdict::NonNull(Dereferenceable::Class(class)) => Some(class),
            LoadVerdict::NonNull(Dereferenceable::WeakPayload | Dereferenceable::NoClassLayout)
            | LoadVerdict::MayBeNull
            | LoadVerdict::ReadsRawSlot => None,
        }
    }
}

/// The conclusion about one local binding of a pointer type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BindingVerdict {
    /// A pointer wrapper proven non-null.
    ProvenNonNull,
    /// A pointer wrapper no proof says is non-null.
    NullabilityNotProven,
}

impl BindingVerdict {
    /// The verdict for a binding of type `ty` and nullability `nullability`, or
    /// `None` when the binding is no pointer wrapper.
    pub(super) fn of(ty: &HirType, nullability: PointerNullability) -> Option<Self> {
        match (ty.is_nonnull_pointer(), nullability) {
            (false, _) => None,
            (true, PointerNullability::NonNull) => Some(BindingVerdict::ProvenNonNull),
            (true, PointerNullability::MaybeNull) => Some(BindingVerdict::NullabilityNotProven),
        }
    }

    /// `true` when the binding's loads are stamped `!nonnull`.
    pub(super) fn is_nonnull(self) -> bool {
        matches!(self, BindingVerdict::ProvenNonNull)
    }
}

/// Where a field-load verdict was reached: the function (none inside a lambda)
/// and the access node.
#[derive(Debug, Clone, Copy)]
pub(super) struct LoadSite {
    /// The function whose body holds the access.
    pub(super) function: Option<FunctionId>,
    /// The field access.
    pub(super) node: HirNodeId,
}

/// Where a binding verdict was reached.
#[derive(Debug, Clone, Copy)]
pub(super) struct BindingSite<'a> {
    /// The function that declares the binding.
    pub(super) function: FunctionId,
    /// Its name, for the line's detail.
    pub(super) function_name: &'a str,
    /// The binding's name.
    pub(super) local: &'a str,
}
