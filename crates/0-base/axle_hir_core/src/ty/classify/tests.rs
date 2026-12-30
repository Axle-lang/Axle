//! Tests for the classification predicates on [`HirType`].

use axle_common::IntKind;

use super::EnumPayloadDrop;
use crate::ids::{ArenaId, TypeId};
use crate::positions::TypeParamIndex;
use crate::ty::{ArraySize, HirType, ProvenAlign, ScalarSignedness};
#[test]
fn test_scalar_signedness_unsigned_types_are_unsigned() {
    for ty in [HirType::U8, HirType::U16, HirType::U32, HirType::U64] {
        assert_eq!(ty.scalar_signedness(), ScalarSignedness::Unsigned);
        assert!(ty.is_integer());
    }
    for ty in [HirType::I8, HirType::I16, HirType::I32, HirType::I64] {
        assert_eq!(ty.scalar_signedness(), ScalarSignedness::Signed);
    }
}

#[test]
fn test_scalar_signedness_non_integers_default_to_signed() {
    // The inert default. `Bool` in particular must stay `Signed` here
    // even though `i1` zero-extends — the extension is decided by the
    // width, and claiming `Unsigned` would say something false about a
    // type that has no arithmetic signedness at all.
    for ty in [
        HirType::Bool,
        HirType::Char,
        HirType::F32,
        HirType::F64,
        HirType::String,
        HirType::Unit,
    ] {
        assert_eq!(ty.scalar_signedness(), ScalarSignedness::Signed);
        assert!(!ty.is_integer());
    }
}

/// A vector's signedness is its lane's. The stamp a vector `>>` reads comes
/// from here, so an unsigned lane answering the inert `Signed` default
/// would lower `u32x8 >> n` to `ashr`.
#[test]
fn test_scalar_signedness_vector_answers_for_its_lane() {
    let lanes = |elem: HirType| HirType::Vec {
        elem: Box::new(elem),
        lanes: 8,
    };
    assert_eq!(
        lanes(HirType::U32).scalar_signedness(),
        ScalarSignedness::Unsigned
    );
    assert_eq!(
        lanes(HirType::I32).scalar_signedness(),
        ScalarSignedness::Signed
    );
    assert_eq!(
        lanes(HirType::F32).scalar_signedness(),
        ScalarSignedness::Signed
    );
}

#[test]
fn test_int_kind_pairs_each_unsigned_width_with_its_signed_twin() {
    // Width and signedness come off one answer, so they cannot drift:
    // flipping the sign of `uN`'s kind must land exactly on `iN`'s.
    for (signed, unsigned) in [
        (HirType::I8, HirType::U8),
        (HirType::I16, HirType::U16),
        (HirType::I32, HirType::U32),
        (HirType::I64, HirType::U64),
    ] {
        let (s, u) = (signed.int_kind(), unsigned.int_kind());
        assert_eq!(s.map(|k| k.bits()), u.map(|k| k.bits()));
        assert_eq!(s.map(IntKind::flip_sign), u);
        assert_eq!(signed.int_bit_width(), unsigned.int_bit_width());
        assert_eq!(signed.storage_size_bytes(), unsigned.storage_size_bytes());
    }
}

#[test]
fn test_mono_dimension_unsigned_has_its_own_slot_not_the_signed_one() {
    // The dimension keys which instantiated body a generic call reaches,
    // so `u32` sharing `"i32"` would hand `ArrayList<u32>` the body
    // compiled to compare, divide and print its elements as signed —
    // sorting four billion below one.
    for ty in [HirType::U8, HirType::U16, HirType::U32] {
        assert_eq!(ty.mono_dimension(), Some("u32"));
    }
    assert_eq!(HirType::U64.mono_dimension(), Some("u64"));

    for (signed, unsigned) in [
        (HirType::I8, HirType::U8),
        (HirType::I16, HirType::U16),
        (HirType::I32, HirType::U32),
        (HirType::I64, HirType::U64),
    ] {
        assert_ne!(
            signed.mono_dimension(),
            unsigned.mono_dimension(),
            "{signed:?} and {unsigned:?} must not share an instantiation"
        );
    }
}

/// `Char` is a 32-bit codepoint that is **not** an arithmetic
/// integer, and the pointer / vector wrappers are never integers.
/// These are the dangerous frontiers of the "signed integers only"
/// invariant: a future "simplification" folding `Char` into
/// `is_integer` would not break any other `ty/` test, only surface
/// far downstream (const-fold out of range, `Char→I64` widening
/// wrongly accepted). This test locks the boundary.
#[test]
fn is_integer_rejects_char_pointers_and_vectors() {
    assert!(HirType::I32.is_integer());
    assert!(!HirType::Char.is_integer());
    assert!(!HirType::Bool.is_integer());
    assert!(!HirType::HeapOwned(Box::new(HirType::I32)).is_integer());
    assert!(!HirType::Ptr(Some(Box::new(HirType::I8))).is_integer());
    assert!(!HirType::Vec {
        elem: Box::new(HirType::I32),
        lanes: 4,
    }
    .is_integer());
}

/// `is_tagged_nullable_inner` decides the `T | null` representation:
/// a non-pointer scalar or an inline aggregate (`0` is a valid value, no spare
/// null sentinel) needs the tagged `{ i1, T }` struct, while every
/// pointer-shaped inner — and `Unit`, the bare `null` literal's
/// floor — keeps the opaque-pointer (null = null pointer) form.
#[test]
fn is_tagged_nullable_inner_value_primitives_and_inline_aggregates() {
    for t in [
        HirType::I8,
        HirType::I16,
        HirType::I32,
        HirType::I64,
        HirType::F32,
        HirType::F64,
        HirType::Bool,
        HirType::Char,
    ] {
        assert!(t.is_tagged_nullable_inner(), "{t:?} must be tagged");
    }
    // An aggregate laid out inline has no spare pattern either.
    for t in [
        HirType::Tuple(Vec::new().into()),
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(3),
        },
    ] {
        assert!(t.is_tagged_nullable_inner(), "{t:?} must be tagged");
    }
    for t in [
        HirType::Unit,
        HirType::String,
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirType::HeapShared(Box::new(HirType::I32)),
        HirType::Borrow(Box::new(HirType::I32)),
        HirType::Nullable(Box::new(HirType::I32)),
        HirType::User(TypeId::new(1)),
    ] {
        assert!(!t.is_tagged_nullable_inner(), "{t:?} must NOT be tagged");
    }
}

/// `is_freeable` gates the user `drop ...` statement, and **neither half
/// of a refcounted pair passes it**.
///
/// The block is released by `axle_shared_free` when the strong count
/// reaches zero. `libc::free` on it — through the strong handle or the weak
/// view — returns a block the value does not own and leaves the count and
/// the `{strong, weak}` header behind. Both are pointer-like, which is
/// exactly why the test says so: pointer-like is the property that makes the
/// strong half look freeable while the weak one is excluded.
///
/// This is the type-model half of the gate; the two `compile_fail` samples
/// (`free_of_a_shared_rejected`, `s08_free_weak_rejected`) are the
/// end-to-end half.
#[test]
fn is_freeable_excludes_both_halves_of_a_refcounted_pair() {
    let owned = HirType::HeapOwned(Box::new(HirType::I32));
    let shared = HirType::HeapShared(Box::new(HirType::I32));
    let weak = HirType::HeapWeak(Box::new(HirType::I32));
    // An owning pointer is the shape `free` exists for.
    assert!(owned.is_freeable());
    // Both refcounted shapes are pointer-like and neither is freeable.
    assert!(shared.is_pointer_like());
    assert!(!shared.is_freeable());
    assert!(weak.is_pointer_like());
    assert!(!weak.is_freeable());
}

/// The E0729 gate and codegen's `abi64_encoding_of` both read this
/// predicate; the corpus exercises the admitted half end to end, so the
/// refusal half is the one pinned here.
#[test]
fn test_loaded_pointer_alignment_only_a_shared_handle_states_one() {
    let shared = HirType::HeapShared(Box::new(HirType::I32));
    assert_eq!(
        shared.loaded_pointer_alignment(),
        Some(ProvenAlign::Sixteen)
    );
    assert_eq!(
        HirType::Nullable(Box::new(shared)).loaded_pointer_alignment(),
        Some(ProvenAlign::Sixteen),
        "null satisfies any alignment, so a nullable handle inherits it"
    );
    assert_eq!(
        HirType::HeapOwned(Box::new(HirType::I32)).loaded_pointer_alignment(),
        None
    );
    assert_eq!(
        HirType::Nullable(Box::new(HirType::I32)).loaded_pointer_alignment(),
        None,
        "a nullable value is a tagged aggregate"
    );
}

#[test]
fn is_handle_portable_admits_the_round_trip_set_and_refuses_the_rest() {
    for ty in [
        HirType::I64,
        HirType::U8,
        HirType::F64,
        HirType::Bool,
        HirType::Char,
        HirType::Unit,
        HirType::String,
        HirType::Ptr(None),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirType::HeapShared(Box::new(HirType::I32)),
        HirType::HeapWeak(Box::new(HirType::I32)),
        HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0)),
        HirType::Borrow(Box::new(HirType::I32)),
        HirType::Tuple(vec![HirType::I32].into()),
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        },
        HirType::User(TypeId::new(1)),
    ] {
        assert!(ty.is_handle_portable(), "{ty:?} must cross the handle slot");
    }
    // `Nullable` and `Error` fit one register, yet have no `i64` transport.
    for ty in [
        HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: 4,
        },
        HirType::Range(Box::new(HirType::I32)),
        HirType::Nullable(Box::new(HirType::I32)),
        HirType::Future(Box::new(HirType::I32)),
        HirType::TypeParam(TypeParamIndex::new(0)),
        HirType::Error,
    ] {
        assert!(!ty.is_handle_portable(), "{ty:?} must NOT be portable");
    }
}

#[test]
fn is_freeable_covers_dynamic_arrays_and_raw_ptr_but_not_arena_or_inline_storage() {
    let arr = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    };
    let inline = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(4),
    };
    let arena = HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0));
    assert!(arr.is_freeable());
    // An arena block goes back with its arena; an inline array has no pointer.
    assert!(!arena.is_freeable());
    assert!(!inline.is_freeable());
    assert!(HirType::Borrow(Box::new(HirType::I32)).is_freeable());
    assert!(HirType::Ptr(None).is_freeable());
    // String owns its buffer through the AxleString ABI — not user-freeable.
    assert!(!HirType::String.is_freeable());
    // A plain scalar is not freeable.
    assert!(!HirType::I32.is_freeable());
}

/// `enum_payload_owns_resource` is the single predicate the enum
/// declaration gate, the drop-insertion owning-enum collector, and the
/// codegen `drop_enum` variant collector all read. It must answer `true`
/// for exactly the payload fields a `DropEnumPayload` can free — `string`,
/// an owning object `HeapOwned<User>`, a `Shared<T>` / `Weak<T>` reference,
/// and a dynamic `T[]` buffer — and `false` for scalars (own nothing), a
/// static `T[N]` (inline), and a boxed non-class `HeapOwned`.
#[test]
fn enum_payload_drop_names_the_release_mechanism_for_each_owning_shape() {
    // The half a bare predicate cannot express, and the half codegen must
    // not re-derive: *which* teardown each owning payload gets. A wrong shape
    // here is a wrong free — a leak, a double-free, or a dtor that never
    // runs — so each is pinned rather than only "owns something".
    let class = TypeId::new(3);
    assert_eq!(
        HirType::String.enum_payload_drop(),
        EnumPayloadDrop::StringFree
    );
    assert_eq!(
        HirType::HeapOwned(Box::new(HirType::User(class))).enum_payload_drop(),
        EnumPayloadDrop::Object(class),
        "the class travels with the shape so the emit site resolves the dtor without re-peeling"
    );
    assert_eq!(
        HirType::HeapShared(Box::new(HirType::User(class))).enum_payload_drop(),
        EnumPayloadDrop::SharedDec
    );
    assert_eq!(
        HirType::HeapWeak(Box::new(HirType::User(class))).enum_payload_drop(),
        EnumPayloadDrop::WeakDec,
        "a weak payload releases the weak count only — never a strong dtor/free"
    );
    assert_eq!(
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
        .enum_payload_drop(),
        EnumPayloadDrop::DynArray
    );
    // A boxed non-class `HeapOwned` is not a representable object payload:
    // it must classify as owning *nothing*, not as an `Object` with no class.
    assert_eq!(
        HirType::HeapOwned(Box::new(HirType::I32)).enum_payload_drop(),
        EnumPayloadDrop::None
    );
    assert_eq!(
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(4),
        }
        .enum_payload_drop(),
        EnumPayloadDrop::None,
        "a static T[N] is inline — no allocation to release"
    );
}

#[test]
fn enum_payload_owns_resource_string_object_shared_weak_and_dynamic_array() {
    let owned_obj = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(3))));
    assert!(HirType::String.enum_payload_owns_resource());
    assert!(owned_obj.enum_payload_owns_resource());
    // Scalars own nothing.
    assert!(!HirType::I32.enum_payload_owns_resource());
    assert!(!HirType::Bool.enum_payload_owns_resource());
    // A boxed non-class `HeapOwned` is not a representable object payload.
    assert!(!HirType::HeapOwned(Box::new(HirType::I32)).enum_payload_owns_resource());
    // Refcounted references own a strong / weak edge the drop path releases.
    assert!(
        HirType::HeapShared(Box::new(HirType::User(TypeId::new(3)))).enum_payload_owns_resource()
    );
    assert!(HirType::HeapWeak(Box::new(HirType::User(TypeId::new(3)))).enum_payload_owns_resource());
    // A dynamic `T[]` owns its heap buffer.
    assert!(HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    }
    .enum_payload_owns_resource());
    // A static `T[N]` is inline — no allocation, owns nothing here.
    assert!(!HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(4),
    }
    .enum_payload_owns_resource());
}

#[test]
fn pointer_like_classification() {
    let arena = HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0));
    assert!(arena.is_pointer_like());
    assert!(HirType::HeapWeak(Box::new(HirType::I32)).is_pointer_like());
    assert!(!HirType::I32.is_pointer_like());
    assert!(!HirType::Ptr(None).is_pointer_like());
}
