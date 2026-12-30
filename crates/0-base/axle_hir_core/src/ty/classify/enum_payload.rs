//! What the payload of an enum owes at its release: [`EnumPayloadDrop`], one
//! shape per payload field type, and the two questions read off it.
//!
//! Entry invariant: a fully-resolved type. Exit invariant: one exhaustive match,
//! [`HirType::enum_payload_drop`], so a new variant must be classified before the
//! crate compiles.

use crate::ids::TypeId;
use crate::ty::{ArraySize, HirType};

/// How one payload field of a payload-bearing enum is released at scope exit.
///
/// The answer to *both* halves of the teardown question — whether the field
/// owns anything, and by which of the five mechanisms it is released — so the
/// two cannot be answered separately and disagree. Produced solely by
/// [`HirType::enum_payload_drop`]; read by the enum-declaration gate, the
/// `drop_insertion` collector, and codegen's `DropEnumPayload` lowering.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EnumPayloadDrop {
    /// Owns nothing: a scalar, a borrow, an inline `T[N]`, a boxed non-class
    /// `HeapOwned`. The variant falls through the teardown `switch`.
    None,
    /// A `string` — free its buffer with `axle_string_free`.
    StringFree,
    /// An owning object pointer `HeapOwned<User>` — run the class destructor
    /// (when it has one), then free the allocation. Carries the class so the
    /// emit site resolves the destructor without re-peeling the type.
    Object(TypeId),
    /// A `Shared<T>` — a strong `RefcountDec` (destructor then
    /// `axle_shared_free` on the last drop).
    SharedDec,
    /// A `Weak<T>` — a null-safe `axle_weak_decrement`.
    WeakDec,
    /// A dynamic `T[]` — the per-element cleanup walk, then the tier-correct
    /// buffer free.
    DynArray,
}

impl HirType {
    /// `true` for a payload field type whose value owns a heap resource
    /// the enum's tag-keyed `DropEnumPayload` must release at scope exit:
    /// `String` (freed by `axle_string_free`), an owning object pointer
    /// `HeapOwned<User>` (freed by its dtor-then-free), a `Shared<T>` /
    /// `Weak<T>` reference (a strong `RefcountDec` / a `WeakDec`), and a
    /// dynamic `T[]` buffer (a per-element walk then a tier-correct free). A
    /// scalar payload owns nothing and returns `false`, as does a static
    /// `T[N]` (inline, no allocation).
    ///
    /// Single source of truth: the enum-declaration gate
    /// (`type_def::enum_`), the `drop_insertion` owning-enum collector, and
    /// the codegen `drop_enum` variant collector all key off this one
    /// predicate, so the three sites can never disagree on which payload
    /// fields carry a resource (a disagreement would leak or double-free).
    ///
    /// Derived from [`enum_payload_drop`](Self::enum_payload_drop) rather than
    /// matching on its own: *which* fields own a resource and *how each is
    /// released* are the same question asked twice, and answering it twice
    /// invites the two answers to drift.
    pub fn enum_payload_owns_resource(&self) -> bool {
        !matches!(self.enum_payload_drop(), EnumPayloadDrop::None)
    }

    /// `true` when an enum built from an operand of this type becomes the owner of
    /// what the operand held, so the operand must have been its owner to give.
    ///
    /// A `Shared<T>` operand is not: the constructor takes a reference of its own,
    /// which the enum's release gives back.
    pub fn enum_payload_is_taken_over(&self) -> bool {
        !matches!(
            self.enum_payload_drop(),
            EnumPayloadDrop::None | EnumPayloadDrop::SharedDec
        )
    }

    /// How a payload field of this type is released by the enum's tag-keyed
    /// `DropEnumPayload` at scope exit — the teardown *shape*, not merely
    /// whether one is needed.
    ///
    /// # Why this returns a shape and not a bool
    ///
    /// Codegen needs the shape (free a string? run a dtor? decrement a
    /// refcount? walk an array?) and every other consumer needs only "does it
    /// own anything". Two functions deriving the same partition would diverge
    /// into a `DropEnumPayload` that frees nothing — a silent leak. One
    /// function returning the shape, with the predicate above as its
    /// projection, makes the disagreement unrepresentable.
    ///
    /// Enumerated with no wildcard, so a future pointer variant must be
    /// classified here explicitly before it can slip into a payload.
    pub fn enum_payload_drop(&self) -> EnumPayloadDrop {
        match self {
            HirType::String => EnumPayloadDrop::StringFree,

            // An owning object pointer carries a heap allocation (and a
            // possible destructor); a boxed non-class `HeapOwned` is not a
            // representable payload, so only `HeapOwned<User>` qualifies.
            HirType::HeapOwned(inner) => {
                if let HirType::User(id) = inner.as_ref() {
                    EnumPayloadDrop::Object(*id)
                } else {
                    EnumPayloadDrop::None
                }
            }

            // A `Shared<T>` / `Weak<T>` payload owns a refcount edge the enum's
            // `DropEnumPayload` releases (strong `RefcountDec` / `WeakDec`); the
            // matching construct-time inc is raised by `refcount_balance`.
            HirType::HeapShared(_) => EnumPayloadDrop::SharedDec,
            HirType::HeapWeak(_) => EnumPayloadDrop::WeakDec,

            // A dynamic `T[]` payload owns its heap buffer (and, for an owning
            // element type, its per-slot resources); the enum's `DropEnumPayload`
            // frees it from the raw union pointer. A static `T[N]` is inline and
            // owns nothing here.
            HirType::Array { size, .. } => match size {
                ArraySize::Dynamic => EnumPayloadDrop::DynArray,
                ArraySize::Static(_) => EnumPayloadDrop::None,
            },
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
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => EnumPayloadDrop::None,
        }
    }
}
