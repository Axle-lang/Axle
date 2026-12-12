//! Which declared array types hold slots that owe per-slot work.
//!
//! Entry: a binding's declared type and the program's type facts. Exit: one
//! answer per slot shape — a teardown to dispatch, a count to balance, a heap
//! object or an inner buffer to free, a struct laid out in a frame array.
//!
//! Each reads the type alone: who may release the slots is
//! [`super::elem_ownership`]'s question.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{ArraySize, HirType};

use axle_hir::program::HirTypeDef;

/// The struct elements of a `T[N]` laid out in the frame, each owing a
/// teardown of the storage its fields hold.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) struct InlineValueElements {
    pub(in super::super) struct_id: TypeId,
    pub(in super::super) count: u64,
}

impl InlineValueElements {
    /// `Some` when `ty` is a static array of a struct with a destructor.
    pub(in super::super) fn of(
        ty: &HirType,
        has_dtor: &HashSet<TypeId>,
        types: &[(TypeId, HirTypeDef)],
    ) -> Option<Self> {
        let HirType::Array {
            size: ArraySize::Static(count),
            elem,
        } = ty
        else {
            return None;
        };
        let HirType::User(struct_id) = elem.as_ref() else {
            return None;
        };
        (has_dtor.contains(struct_id) && axle_hir::program::is_struct_value(types, *struct_id))
            .then_some(Self {
                struct_id: *struct_id,
                count: *count,
            })
    }
}

/// The element a dynamic `T[]` of this declared type holds.
///
/// [`HirType::peel_pointer`] covers the `HeapOwned<elem>` spelling a buffer
/// local takes once the allocation has been routed, which is the same peel
/// `emit_dec` applies before it classifies.
fn dynamic_slot_element(ty: &HirType) -> Option<&HirType> {
    match ty {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } => Some(elem.as_ref()),
        other => other.peel_pointer(),
    }
}

/// [`dynamic_slot_element`], unless the slots are `Shared<U>` / `Weak<U>`:
/// those are refcount arithmetic, not releases, and `classify` routes them
/// before it ever asks about ownership.
fn dynamic_slot_element_released_by_walk(ty: &HirType) -> Option<&HirType> {
    dynamic_slot_element(ty)
        .filter(|elem| !matches!(elem, HirType::HeapShared(_) | HirType::HeapWeak(_)))
}

/// Whether a dynamic `T[]` of this declared type owes a per-slot teardown.
///
/// Three element shapes answer yes: a class with a destructor (the walk runs
/// it, then frees the object), a trait (the walk dispatches on the slot's
/// `__type_id` and runs the concrete class's teardown), and a struct whose
/// fields hold storage (the walk runs its destructor on the slot itself).
pub(super) fn has_per_slot_teardown(
    ty: &HirType,
    has_dtor: &HashSet<TypeId>,
    traits: &HashSet<TypeId>,
) -> bool {
    dynamic_slot_element_released_by_walk(ty)
        .and_then(|elem| elem.peel_class_id())
        .is_some_and(|c| has_dtor.contains(&c) || traits.contains(&c))
}

/// Whether a dynamic `T[]` of this declared type holds slots that owe a
/// refcount release — the `Shared<U>` / `Weak<U>` arrays.
///
/// They are not object owners ([`has_per_slot_teardown`] excludes them: a
/// decrement balances a count, it does not free storage), but they are still
/// **owned slots**: overwriting one must decrement what it held. The reclaim
/// proof is asked about them for that reason, and the same store-never-read
/// walk answers it.
pub(super) fn has_refcount_slot(ty: &HirType) -> bool {
    dynamic_slot_element(ty)
        .is_some_and(|elem| matches!(elem, HirType::HeapShared(_) | HirType::HeapWeak(_)))
}

/// Whether a dynamic `T[]` of this declared type holds buffers of its own — a
/// `T[][]`, whose every live slot is a header-prefixed allocation the walk
/// frees when the array is proven the one route to it.
pub(super) fn holds_owned_buffers(ty: &HirType) -> bool {
    dynamic_slot_element(ty).is_some_and(HirType::is_dynamic_array)
}

/// Whether a dynamic `T[]` of this declared type holds heap-class objects the
/// array would own — [`has_per_slot_teardown`] without the destructor
/// requirement. A struct or enum element is stored inline and is not one, and a
/// stdlib handle holds a registry index rather than an address.
pub(super) fn holds_heap_class(
    ty: &HirType,
    types: &[(TypeId, HirTypeDef)],
    handle_classes: &HashSet<TypeId>,
) -> bool {
    dynamic_slot_element_released_by_walk(ty)
        .and_then(|elem| elem.peel_class_id())
        .is_some_and(|class| axle_hir::program::is_heap_class(types, handle_classes, class))
}
