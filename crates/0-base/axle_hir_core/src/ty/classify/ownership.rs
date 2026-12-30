//! Ownership classification of [`HirType`]: what releases a value, whether it
//! names heap storage, and which shapes are refcounted or freeable.
//!
//! Entry invariant: a fully-resolved type. Exit invariant: exhaustive matches
//! (or derivations from one), so a new variant must be classified before the
//! crate compiles; the teardown partition is answered once, by
//! [`HirType::enum_payload_drop`].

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
        self.enum_payload_owns_resource()
            && !matches!(self.enum_payload_drop(), EnumPayloadDrop::SharedDec)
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

    /// `true` when a value of this type is a reference a borrow of it would
    /// share — the shape E0513 keeps from escaping its owner, and the one
    /// `param_ref_attrs` may stamp `nocapture` on. Primitives, `string`,
    /// `TypeParam`, raw `ptr<T>` (already `unsafe`-gated), tuples, ranges and
    /// SIMD vectors are passed by value.
    ///
    /// Two exclusions are deliberate, spelled here so they are not "fixed"
    /// into the gate:
    /// - **`Array` (`T[]`)** — a dynamic array is a pointer, but an array
    ///   parameter is not modelled as a second-class borrow: the stdlib
    ///   forwards and stores array parameters as an ownership transfer
    ///   (`ByteArrayInputStream(data : i8[])` stores `data`), and
    ///   array lifetime is governed by the tier / owned-field model.
    /// - **`Function` / `Future`** — an escaping closure or handle is
    ///   governed by capture ownership and the concurrency handle model.
    pub fn is_escapable_ref(&self) -> bool {
        match self {
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _)
            | HirType::User(_)
            | HirType::TraitObject { .. } => true,
            // A nullable reference is still a reference once non-null.
            HirType::Nullable(inner) => inner.is_escapable_ref(),
            HirType::Array { .. }
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Tuple(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::Ptr(_)
            | HirType::TypeParam(_)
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
            | HirType::String
            | HirType::Error => false,
        }
    }

    /// `true` for a binding whose scope-exit teardown is a *strong*
    /// reference-count decrement: a strict `HeapShared<T>` and a
    /// `Nullable<HeapShared<T>>` (the value `Weak.upgrade` recovers).
    /// Both share one runtime path — the `RefcountInc` / `RefcountDec`
    /// nodes lower to the null-safe `axle_refcount_{increment,decrement}`
    /// calls — so the `Nullable` form balances with the same inc/dec as
    /// the strict one.
    ///
    /// Single source of truth for the strong-refcount taxonomy: the
    /// `refcount_balance` pass increments exactly this set at every alias
    /// site and `drop_insertion` decrements exactly this set at scope
    /// exit, so the two can never drift (a drift would leak or
    /// double-free). `HeapWeak<T>` is deliberately **excluded** — it is
    /// released with a `WeakDec` that has no `WeakInc` counterpart, so its
    /// alias-balancing is a slot collapse owned by `drop_insertion`, not a
    /// per-alias strong inc.
    pub fn is_strong_refcounted(&self) -> bool {
        match self {
            HirType::HeapShared(_) => true,
            // A `Nullable<HeapShared<T>>` shares the strong-refcount path;
            // any other nullable inner does not.
            HirType::Nullable(inner) => matches!(inner.as_ref(), HirType::HeapShared(_)),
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
            | HirType::String
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }

    /// Whether this is a `Weak<T>` handle, or one that may be null: the operand
    /// `upgrade` takes.
    pub fn is_weak_handle(&self) -> bool {
        matches!(self, HirType::HeapWeak(_))
            || matches!(self, HirType::Nullable(inner) if matches!(inner.as_ref(), HirType::HeapWeak(_)))
    }

    /// Whether a slot of this type holds a count, strong or weak, rather than
    /// the object itself: releasing it gives the count back and frees nothing
    /// another handle still names.
    pub fn is_counted_handle(&self) -> bool {
        self.is_strong_refcounted() || self.is_weak_handle()
    }

    /// `true` for types a user `drop ...` may release: the owning /
    /// borrowing pointer variants, a **dynamic** `T[]` (lowered as
    /// `new T[n]`), and the raw `ptr` type (libc bindings).
    ///
    /// A static `T[N]` is an inline aggregate, not an allocation: it has no
    /// pointer to hand to a release. `ArenaRef` is excluded because arena
    /// storage is reclaimed by resetting the arena, never object by object —
    /// releasing one block through the allocator would free (or corrupt) the
    /// chunk it was bumped from.
    ///
    /// `HeapWeak<T>` is deliberately excluded — and this is why the set
    /// is enumerated here rather than delegating to [`Self::is_pointer_like`],
    /// which *does* include it. A weak reference does not own the block:
    /// it aliases a `HeapShared` allocation whose lifetime is governed by
    /// the strong refcount (released by `axle_shared_free` when the
    /// strong count reaches zero), and its own scope-exit drop is a weak
    /// release (`axle_weak_decrement`). Letting `drop weak` through the
    /// gate would request a manual free on a non-owning view — a
    /// double-free / decrement-imbalance hazard the `HeapWeak` /
    /// `HeapShared` split exists precisely to forbid.
    ///
    /// `String` is also excluded: it owns its buffer through the
    /// `AxleString` ABI and is freed by `axle_string_free` at scope
    /// exit, not by user `drop ...`.
    ///
    /// Enumerated (no wildcard) so a future pointer variant must be
    /// classified here explicitly rather than silently inheriting a
    /// freeable / non-freeable verdict.
    pub fn is_freeable(&self) -> bool {
        match self {
            HirType::HeapOwned(_)
            | HirType::Borrow(_)
            | HirType::Array {
                size: ArraySize::Dynamic,
                ..
            }
            | HirType::Ptr(_) => true,
            // A refcounted block is released by `axle_shared_free` at zero, never
            // by `libc::free` — a manual `free` asks for a release of a block the
            // value does not own. `HeapWeak` was excluded for the same reason.
            HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::ArenaRef(..)
            | HirType::Array {
                size: ArraySize::Static(_),
                ..
            }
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
            | HirType::String
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }

    /// `true` when a value of this type is, or lays out inside itself, a
    /// `User` value: bare, under a nullable, in a tuple or in a fixed-size
    /// array. A copy of such a value copies that `User` value with it, which
    /// is what a reader looking for a second name of a struct has to follow.
    /// A dynamic array is a handle to its elements and answers `false`.
    pub fn may_carry_a_struct_value(&self) -> bool {
        match self {
            HirType::User(_) => true,
            HirType::Nullable(inner) => inner.may_carry_a_struct_value(),
            HirType::Tuple(shape) => shape.elems.iter().any(HirType::may_carry_a_struct_value),
            HirType::Array {
                elem,
                size: ArraySize::Static(_),
            } => elem.may_carry_a_struct_value(),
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
            | HirType::String
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }

    /// `true` when a value of this type may hand on a pointer it was built
    /// from: it names heap storage, or it is a `User` value (a struct, an enum
    /// or a class-by-value) whose fields this predicate does not look through.
    pub fn can_carry_storage(&self) -> bool {
        self.names_heap_storage() || matches!(self, HirType::User(_))
    }

    /// `true` when a binding of this type **names heap storage** somebody has
    /// to release: an owned object, a string, or a dynamic array's buffer.
    ///
    /// Read through `Nullable`, since a nullable owner still owns what it
    /// holds. A borrow and an arena reference own nothing by construction; a
    /// share is balanced rather than released once, so its discipline is
    /// refcounting and not a release; a static `T[N]` and every scalar are
    /// the frame's. Whether a *particular binding's* dynamic array was
    /// routed to the frame is a stamp on the allocation that initialises it
    /// (`HirExprKind::array_strategy`), not a property of the type.
    pub fn names_heap_storage(&self) -> bool {
        match self {
            HirType::Nullable(inner) => inner.names_heap_storage(),
            HirType::HeapOwned(_) | HirType::String => true,
            HirType::Array { .. } => self.is_dynamic_array(),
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
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::ArenaId;
    use crate::positions::TypeParamIndex;

    const CLASS: TypeId = TypeId::new(3);
    const STATIC_LEN: u64 = 2;

    fn boxed(ty: HirType) -> Box<HirType> {
        Box::new(ty)
    }

    #[test]
    fn test_is_escapable_ref_nullable_follows_its_inner() {
        let owned_nullable = HirType::Nullable(boxed(HirType::HeapOwned(boxed(HirType::I32))));
        assert!(owned_nullable.is_escapable_ref());
        assert!(
            HirType::Nullable(boxed(HirType::Nullable(boxed(HirType::User(CLASS)))))
                .is_escapable_ref()
        );
        assert!(!HirType::Nullable(boxed(HirType::I32)).is_escapable_ref());
    }

    #[test]
    fn test_is_escapable_ref_owning_and_borrowed_shapes_escape() {
        for ty in [
            HirType::HeapOwned(boxed(HirType::I32)),
            HirType::HeapShared(boxed(HirType::I32)),
            HirType::HeapWeak(boxed(HirType::I32)),
            HirType::Borrow(boxed(HirType::I32)),
            HirType::ArenaRef(boxed(HirType::I32), ArenaId::new(0)),
            HirType::User(CLASS),
            HirType::TraitObject {
                trait_id: CLASS,
                args: Vec::new(),
            },
        ] {
            assert!(
                ty.is_escapable_ref(),
                "{ty:?} must be an escapable reference"
            );
        }
    }

    /// A dynamic array is deliberately not a second-class borrow, and a closure
    /// or a handle is governed by capture ownership: none of these may be
    /// reported as an escapable reference.
    #[test]
    fn test_is_escapable_ref_values_arrays_and_handles_do_not_escape() {
        for ty in [
            HirType::I32,
            HirType::String,
            HirType::Array {
                elem: boxed(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirType::Tuple(vec![HirType::I32].into()),
            HirType::Future(boxed(HirType::I32)),
            HirType::Ptr(None),
            HirType::TypeParam(TypeParamIndex::new(0)),
        ] {
            assert!(
                !ty.is_escapable_ref(),
                "{ty:?} must not be an escapable reference"
            );
        }
    }

    #[test]
    fn test_is_strong_refcounted_shared_and_nullable_shared_only() {
        assert!(HirType::HeapShared(boxed(HirType::I32)).is_strong_refcounted());
        assert!(
            HirType::Nullable(boxed(HirType::HeapShared(boxed(HirType::I32))))
                .is_strong_refcounted()
        );
        for ty in [
            HirType::HeapWeak(boxed(HirType::I32)),
            HirType::Nullable(boxed(HirType::HeapWeak(boxed(HirType::I32)))),
            HirType::HeapOwned(boxed(HirType::I32)),
            HirType::Nullable(boxed(HirType::HeapOwned(boxed(HirType::I32)))),
            HirType::Nullable(boxed(HirType::I32)),
        ] {
            assert!(
                !ty.is_strong_refcounted(),
                "{ty:?} must not take a strong decrement"
            );
        }
    }

    #[test]
    fn test_is_weak_handle_weak_and_nullable_weak_only() {
        assert!(HirType::HeapWeak(boxed(HirType::I32)).is_weak_handle());
        assert!(HirType::Nullable(boxed(HirType::HeapWeak(boxed(HirType::I32)))).is_weak_handle());
        for ty in [
            HirType::HeapShared(boxed(HirType::I32)),
            HirType::Nullable(boxed(HirType::HeapShared(boxed(HirType::I32)))),
            HirType::Nullable(boxed(HirType::I32)),
        ] {
            assert!(!ty.is_weak_handle(), "{ty:?} is not a weak handle");
        }
    }

    #[test]
    fn test_is_counted_handle_every_shared_and_weak_spelling() {
        let object = || boxed(HirType::I32);
        for handle in [HirType::HeapShared(object()), HirType::HeapWeak(object())] {
            assert!(handle.is_counted_handle(), "{handle:?}");
            let maybe = HirType::Nullable(boxed(handle));
            assert!(maybe.is_counted_handle(), "{maybe:?}");
        }
        for owner in [HirType::HeapOwned(object()), HirType::I32] {
            let maybe = HirType::Nullable(boxed(owner));
            assert!(!maybe.is_counted_handle(), "{maybe:?}");
        }
    }

    /// A struct value is copied with the `User` value it carries, so every
    /// position that lays a struct out inside the type must answer `true`.
    #[test]
    fn test_may_carry_a_struct_value_under_nullable_tuple_and_static_array() {
        for ty in [
            HirType::User(CLASS),
            HirType::Nullable(boxed(HirType::User(CLASS))),
            HirType::Tuple(vec![HirType::I32, HirType::User(CLASS)].into()),
            HirType::Array {
                elem: boxed(HirType::User(CLASS)),
                size: ArraySize::Static(STATIC_LEN),
            },
        ] {
            assert!(
                ty.may_carry_a_struct_value(),
                "{ty:?} carries a struct value"
            );
        }
    }

    /// A dynamic array and an owning pointer hold a pointer to their elements or
    /// their object, not the struct itself, so neither carries a struct value.
    #[test]
    fn test_may_carry_a_struct_value_pointers_and_tuples_without_a_struct_answer_false() {
        for ty in [
            HirType::Array {
                elem: boxed(HirType::User(CLASS)),
                size: ArraySize::Dynamic,
            },
            HirType::HeapOwned(boxed(HirType::User(CLASS))),
            HirType::Tuple(vec![HirType::I32, HirType::String].into()),
            HirType::Tuple(Vec::new().into()),
        ] {
            assert!(
                !ty.may_carry_a_struct_value(),
                "{ty:?} carries no struct value"
            );
        }
    }

    #[test]
    fn test_can_carry_storage_user_and_owned_buffers_only() {
        for ty in [
            HirType::User(CLASS),
            HirType::HeapOwned(boxed(HirType::I32)),
            HirType::String,
            HirType::Array {
                elem: boxed(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirType::Nullable(boxed(HirType::String)),
        ] {
            assert!(ty.can_carry_storage(), "{ty:?} can carry storage");
        }
        for ty in [
            HirType::I32,
            HirType::HeapShared(boxed(HirType::I32)),
            HirType::HeapWeak(boxed(HirType::I32)),
            HirType::Borrow(boxed(HirType::I32)),
            HirType::Array {
                elem: boxed(HirType::I32),
                size: ArraySize::Static(STATIC_LEN),
            },
        ] {
            assert!(!ty.can_carry_storage(), "{ty:?} cannot carry storage");
        }
    }

    #[test]
    fn test_names_heap_storage_nullable_reads_through_its_inner() {
        assert!(HirType::Nullable(boxed(HirType::String)).names_heap_storage());
        let nested_owned = HirType::HeapOwned(boxed(HirType::I32));
        assert!(
            HirType::Nullable(boxed(HirType::Nullable(boxed(nested_owned)))).names_heap_storage()
        );
        for ty in [
            HirType::Nullable(boxed(HirType::I32)),
            HirType::Nullable(boxed(HirType::User(CLASS))),
            HirType::Nullable(boxed(HirType::HeapShared(boxed(HirType::I32)))),
        ] {
            assert!(!ty.names_heap_storage(), "{ty:?} names no heap storage");
        }
    }

    /// A dynamic array names its buffer; a static array is inline in its parent
    /// and names nothing on the heap.
    #[test]
    fn test_names_heap_storage_dynamic_array_yes_static_array_no() {
        let dynamic = HirType::Array {
            elem: boxed(HirType::I32),
            size: ArraySize::Dynamic,
        };
        let fixed = HirType::Array {
            elem: boxed(HirType::I32),
            size: ArraySize::Static(STATIC_LEN),
        };
        assert!(dynamic.names_heap_storage());
        assert!(!fixed.names_heap_storage());
    }
}
