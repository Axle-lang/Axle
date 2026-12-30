//! What one container slot owes when the element in it goes away.
//!
//! Pipeline role: the single table both halves of the element-reclaim rewrite
//! consult — [`classify`] for a slot a store is about to displace, [`cleanup`]
//! for a slot a `releaseSlot` retires. One table, so a clear releases exactly
//! what a store into the same slot would have; two would be a leak on one side
//! or a double free on the other.
//!
//! Entry invariant: `elem` is the element type **after** monomorphisation —
//! the template's `T` is already the concrete type, which is what makes the
//! verdict decidable here at all.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ArrayElementCleanup;

use axle_hir::expr::{HirExpr, HirExprKind};

/// What the slot owes for an element of type `elem`, `receiver` being the backing
/// array it sits in.
///
/// The single table: `ReclaimWalker::store_disposition` reads it for a
/// displaced element and `resolve_slot_releases` for a retired one, so a clear
/// releases exactly what a store into the same slot would have.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum SlotOwnership {
    /// Nothing to release — a POD element, or a `string` sitting in a buffer this
    /// instance does not own move-in.
    Unowned,
    /// The slot holds one count of a shared reference.
    CoOwned(ArrayElementCleanup),
    /// A single owner was moved into the slot, with the release it owes — `None`
    /// for a value-laid-out or handle element, whose storage the slot does not
    /// own.
    Moved(Option<ArrayElementCleanup>),
}

/// Classify `elem`. Exhaustive on purpose (CONV-003): this is where a type's
/// ownership is decided, so a new `HirType` that owns something must fail to
/// compile here rather than fall through to "releases nothing" — a wildcard would
/// turn a new owning type into a silent leak.
pub(super) fn classify(
    elem: &HirType,
    receiver: &HirExpr,
    owned_string_fields: &HashSet<FieldIndex>,
    trait_ids: &HashSet<TypeId>,
) -> SlotOwnership {
    match elem {
        // A `Trait` element is one owned object whose class is a run-time
        // fact: the store moves it in, and a retired slot is released by the
        // trait's tag dispatch. Without this arm the container would keep the
        // element but never acquire or release it, while the class's synthesized
        // destructor walks the field.
        HirType::User(id) if trait_ids.contains(id) => {
            SlotOwnership::Moved(Some(ArrayElementCleanup::TraitObject(*id)))
        }
        HirType::TraitObject { trait_id, .. } if trait_ids.contains(trait_id) => {
            SlotOwnership::Moved(Some(ArrayElementCleanup::TraitObject(*trait_id)))
        }
        HirType::HeapShared(_) => SlotOwnership::CoOwned(ArrayElementCleanup::RefcountDec(
            elem.peel_class_id(),
            Default::default(),
        )),
        // Bounded to the backing fields stamped at instantiation, so a user's own
        // `string[]` is never walked as a container's element storage.
        HirType::String if backs_owned_strings(receiver, owned_string_fields) => {
            SlotOwnership::Moved(Some(ArrayElementCleanup::FreeString))
        }
        // A weak has no `WeakInc`, so the store moves it; the displaced slot is
        // `WeakDec`'d, never torn down as a strong owner.
        HirType::HeapWeak(_) => SlotOwnership::Moved(Some(ArrayElementCleanup::WeakDec)),
        // A heap-owned **class** moves in and owes its allocation. The
        // `HeapOwned` wrapper is the class-instance spelling — a handle stays
        // bare and a struct or enum is stored inline — so a displaced slot is
        // freed even when the class declares no destructor: `DtorThenFree`
        // skips the absent dtor and still releases the object. Asking
        // `needs_teardown` here would answer "has a dtor", not "owns storage".
        HirType::HeapOwned(inner) if matches!(inner.as_ref(), HirType::User(_)) => {
            match inner.peel_class_id() {
                Some(class) => SlotOwnership::Moved(Some(ArrayElementCleanup::DtorThenFree(class))),
                None => SlotOwnership::Moved(None),
            }
        }
        HirType::String
        | HirType::Bounded { .. }
        | HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::HeapOwned(_)
        | HirType::ArenaRef(_, _)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TraitObject { .. }
        | HirType::TypeParam(_)
        | HirType::Error => SlotOwnership::Unowned,
    }
}

/// The release `elem` owes when its slot is cleared, or `None` when the slot owns
/// nothing to release.
pub(super) fn cleanup(
    elem: &HirType,
    receiver: &HirExpr,
    owned_string_fields: &HashSet<FieldIndex>,
    trait_ids: &HashSet<TypeId>,
) -> Option<ArrayElementCleanup> {
    match classify(elem, receiver, owned_string_fields, trait_ids) {
        SlotOwnership::Unowned => None,
        SlotOwnership::CoOwned(cleanup) => Some(cleanup),
        SlotOwnership::Moved(cleanup) => cleanup,
    }
}

/// `true` when `receiver` reads a backing `string[]` field this instance owns
/// move-in. Bounds the string-teardown blast radius to genuine generic element
/// backings.
fn backs_owned_strings(receiver: &HirExpr, owned_string_fields: &HashSet<FieldIndex>) -> bool {
    matches!(
        &receiver.kind,
        HirExprKind::Field(f) if owned_string_fields.contains(&f.index)
    )
}
