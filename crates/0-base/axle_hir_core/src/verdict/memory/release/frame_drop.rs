//! What a coroutine owns, and how each piece is released.
//!
//! One vocabulary for the payloads no in-body release reaches: an owned frame
//! field still live at teardown, a resolved result a cancel discards unawaited,
//! and a join's collected element results. Written by sema, read by codegen,
//! walked by the runtime — a fact none of the three may re-derive, since
//! nothing downstream can recover which locals sema hoisted onto the frame.

use std::collections::HashSet;

use crate::ids::TypeId;
use crate::positions::FieldIndex;
use crate::ty::HirType;
use crate::verdict::{ArrayElementCleanup, LentArguments};

/// One owned field of a coroutine frame.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrameFieldDrop {
    /// Index of the field in the frame struct — the same index every other
    /// frame access is addressed by, so codegen resolves the byte offset
    /// through the layout rather than carrying a second copy of it.
    pub field: FieldIndex,
    /// The release this field needs.
    pub kind: SlotDropKind,
    /// The creations under which the frame owes that release.
    pub claim: SlotClaim,
}

impl FrameFieldDrop {
    /// `true` when a frame whose creation settled its borrowed arguments as
    /// `lent` owes this release.
    pub fn is_owed_under(&self, lent: LentArguments) -> bool {
        match (self.claim, lent) {
            (SlotClaim::Always, _) | (SlotClaim::LentArgument, LentArguments::FrameTakesOver) => {
                true
            }
            (SlotClaim::LentArgument, LentArguments::CallerKeeps) => false,
        }
    }
}

/// Whether a frame owns a field however it is created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SlotClaim {
    /// The body obtained the value, or the parameter is `own`.
    Always,
    /// A borrowed argument: the frame's only where the creation says it takes
    /// it over ([`LentArguments::FrameTakesOver`]).
    LentArgument,
}

/// One owned `T[]` field of a coroutine frame.
///
/// A list of its own beside [`FrameFieldDrop`]'s, because the runtime releases a
/// value with a null-safe primitive of its own ([`SlotDropKind`]) but has none
/// for an array: the element walk and the buffer's header and allocator tier are
/// the compiler's to emit, so the entry carries the release the body chose and
/// codegen turns it into a function the descriptor names.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FrameArrayDrop {
    /// Index of the field in the frame struct, as for [`FrameFieldDrop::field`].
    pub field: FieldIndex,
    /// The release the body performs on the array.
    pub release: ArrayRelease,
}

/// The release `drop_insertion` chose for an owned `T[]` frame field, read off
/// the statement that performs it in the body.
///
/// Carried whole rather than re-classified from the field's type: whether the
/// elements are the array's own to release is evidence a type does not hold
/// (`ArrayElementCleanup::classify`), and a buffer's tier is a plan of the
/// declaration.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ArrayRelease {
    /// `FreeArray`: the per-slot walk the cleanup selects, then the buffer.
    /// `array` is the field's `T[]` type, which sizes the buffer's free.
    Walked {
        /// The field's `T[]` type.
        array: HirType,
        /// The per-slot cleanup the walk applies before the buffer is freed.
        element_cleanup: ArrayElementCleanup,
    },
    /// `DropArray`: the buffer only, from the plan the declaration classified.
    Buffer {
        /// Whether the buffer carries the `[capacity|length]` header, which
        /// moves the pointer the free is handed.
        has_header: bool,
        /// The byte size a size-tracked allocator tier is freed with, `None`
        /// for a tier that does not need it.
        free_size: Option<u64>,
    },
}

impl ArrayRelease {
    /// `true` for a release that walks the slots before freeing the buffer.
    ///
    /// That release is a superset of [`Self::Buffer`] over the same field: it
    /// frees the same buffer from the same header and tier, and also releases
    /// what the slots own.
    pub fn walks_slots(&self) -> bool {
        match self {
            Self::Walked { .. } => true,
            Self::Buffer { .. } => false,
        }
    }

    /// `true` when a slot walk over the same field frees exactly what `self`
    /// frees: a walk is its own coverage, and a bare buffer free is covered only
    /// when the buffer carries its header and its tier needs no tracked size —
    /// any other buffer is freed from a different pointer or with a size the
    /// walk does not repeat.
    pub fn is_covered_by_walk(&self) -> bool {
        match self {
            Self::Walked { .. } => true,
            Self::Buffer {
                has_header,
                free_size,
            } => *has_header && free_size.is_none(),
        }
    }
}

/// How one owned payload is released, in the vocabulary the runtime reads.
///
/// An enum rather than the `i64` that crosses the ABI (CONV-015), spelled once
/// at the crossing. A frame field's kind is the release `drop_insertion` chose
/// for it (`machine_lowering::frame::release_nulling` reads it off that statement); a
/// value's kind is [`Self::of_value`]'s reading of its type. A payload with no
/// runtime counterpart — a `T[]`'s header-bearing buffer — gets no kind rather
/// than a wrong one: a leak on cancel, never a double free. An array that is a
/// *frame field* is released through [`FrameArrayDrop`] instead, because
/// there the body's own release statement says how; a result or a join element
/// has no such statement and stays unclassified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SlotDropKind {
    /// An owned `string` — `axle_string_free`.
    String,
    /// A `Shared<T>` strong reference — a refcount decrement, then the class
    /// destructor and the shared free on the last drop. Carries the class, when
    /// the referent is one, so codegen can resolve that destructor.
    Shared(Option<TypeId>),
    /// A single owned heap object — the class destructor, then `free`.
    Owned(Option<TypeId>),
}

impl SlotDropKind {
    /// The release a value of type `ty` needs when a coroutine discards it —
    /// a result a cancel drops unawaited, or a join element it never hands on.
    ///
    /// The nullable layer is peeled, so a resolved value under a
    /// `Future<T | null>` is still released; the runtime's primitives are
    /// null-safe. `None` for every other shape, which leaks rather than frees
    /// through a primitive that does not match it.
    ///
    /// `handle_classes` is the program's stdlib handle-class set. `None` for a
    /// handle class however a tier wraps it (its value is an `i64`, and the
    /// `Owned` release would free a number), and for an owned array (whose
    /// header `free` must not be handed past).
    pub fn of_value(ty: &HirType, handle_classes: &HashSet<TypeId>) -> Option<Self> {
        let peeled = ty.peel_nullable();
        match peeled {
            HirType::String => Some(Self::String),
            HirType::HeapShared(inner) => {
                if matches!(inner.as_ref(), HirType::User(id) if handle_classes.contains(id)) {
                    None
                } else {
                    Some(Self::Shared(peeled.peel_class_id()))
                }
            }
            HirType::HeapOwned(inner) => {
                if let HirType::User(id) = inner.as_ref() {
                    (!handle_classes.contains(id)).then_some(Self::Owned(Some(*id)))
                } else {
                    None
                }
            }
            // Named, so a new shape must say whether it owns a payload; no
            // runtime primitive releases a `HeapWeak` or an array's buffer here.
            HirType::Bounded { .. }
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
            | HirType::ArenaRef(..)
            | HirType::HeapWeak(_)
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
            | HirType::Error => None,
        }
    }

    /// The class whose destructor this release runs, if any.
    pub fn class(self) -> Option<TypeId> {
        match self {
            Self::String => None,
            Self::Shared(class) | Self::Owned(class) => class,
        }
    }

    /// The [`axle_common::abi`] discriminant the runtime switches on.
    pub fn abi_discriminant(self) -> i64 {
        match self {
            Self::String => axle_common::abi::SLOT_DROP_STRING,
            Self::Shared(_) => axle_common::abi::SLOT_DROP_SHARED,
            Self::Owned(_) => axle_common::abi::SLOT_DROP_OWNED,
        }
    }

    /// The discriminant for an optional kind — [`axle_common::abi::SLOT_DROP_NONE`]
    /// when there is nothing to release.
    pub fn abi_discriminant_of(kind: Option<Self>) -> i64 {
        kind.map_or(axle_common::abi::SLOT_DROP_NONE, Self::abi_discriminant)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ty::ArraySize;

    /// A borrowed argument is the frame's under one creation only; everything
    /// else is its own under both.
    #[test]
    fn test_is_owed_under_follows_the_creation_for_a_lent_argument_only() {
        let drop = |claim| FrameFieldDrop {
            field: FieldIndex::new(1),
            kind: SlotDropKind::String,
            claim,
        };
        for lent in [LentArguments::FrameTakesOver, LentArguments::CallerKeeps] {
            assert!(drop(SlotClaim::Always).is_owed_under(lent));
        }
        let argument = drop(SlotClaim::LentArgument);
        assert!(argument.is_owed_under(LentArguments::FrameTakesOver));
        assert!(!argument.is_owed_under(LentArguments::CallerKeeps));
    }

    /// The discriminants are the ABI's, not a second numbering.
    #[test]
    fn test_abi_discriminant_is_the_shared_vocabulary() {
        let id = Some(TypeId::new(1));
        assert_eq!(
            SlotDropKind::String.abi_discriminant(),
            axle_common::abi::SLOT_DROP_STRING
        );
        assert_eq!(
            SlotDropKind::Shared(id).abi_discriminant(),
            axle_common::abi::SLOT_DROP_SHARED
        );
        assert_eq!(
            SlotDropKind::Owned(id).abi_discriminant(),
            axle_common::abi::SLOT_DROP_OWNED
        );
    }

    /// A value's kind follows its type, through a nullable layer; a shape with
    /// no runtime release classifies as nothing.
    #[test]
    fn test_of_value_classifies_the_released_shapes_only() {
        let no_handles = HashSet::new();
        let class = TypeId::new(3);
        let owned = HirType::HeapOwned(Box::new(HirType::User(class)));
        assert_eq!(
            SlotDropKind::of_value(&HirType::Nullable(Box::new(owned)), &no_handles),
            Some(SlotDropKind::Owned(Some(class)))
        );
        assert_eq!(
            SlotDropKind::of_value(&HirType::String, &no_handles),
            Some(SlotDropKind::String)
        );
        assert_eq!(SlotDropKind::of_value(&HirType::I64, &no_handles), None);
        assert_eq!(
            SlotDropKind::abi_discriminant_of(None),
            axle_common::abi::SLOT_DROP_NONE
        );
    }

    /// A tier-wrapped handle class is an `i64` box-address handle, and an owned
    /// array is a header-bearing buffer: neither may reach the `Owned` release,
    /// whose libc `free` would be handed a number or an interior address.
    #[test]
    fn test_of_value_refuses_a_wrapped_handle_class_and_a_non_class_owned_payload() {
        let handle = TypeId::new(7);
        let handles = HashSet::from([handle]);
        let wrapped = |t: HirType| HirType::HeapOwned(Box::new(t));
        assert_eq!(
            SlotDropKind::of_value(&wrapped(HirType::User(handle)), &handles),
            None
        );
        assert_eq!(
            SlotDropKind::of_value(
                &HirType::HeapShared(Box::new(HirType::User(handle))),
                &handles
            ),
            None
        );
        let array = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        };
        assert_eq!(SlotDropKind::of_value(&wrapped(array), &handles), None);
        let class = TypeId::new(8);
        assert_eq!(
            SlotDropKind::of_value(&wrapped(HirType::User(class)), &handles),
            Some(SlotDropKind::Owned(Some(class)))
        );
    }
}
