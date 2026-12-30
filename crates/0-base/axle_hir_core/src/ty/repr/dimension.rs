//! ABI-dimension, storage-size and layout classification on
//! [`HirType`] — the "how wide / how laid out" half of the type model.
//!
//! Entry invariant: the input is a fully-resolved `HirType` (no
//! `Inferred`). Exit invariant: each method is a total function over the
//! enum (every variant enumerated, no wildcard) so adding a variant
//! breaks compilation here and forces an explicit dimension verdict —
//! the same compile-time guard the boolean predicates in [`crate::ty::classify`]
//! rely on. Sibling of [`crate::ty::classify`] (boolean type predicates).

use crate::ty::HirType;

/// The mono-dimension tags that mangle a generic instantiation's
/// element ABI (`ArrayList$i64`, `HashMap$string$i64`, …). The SSOT both
/// [`HirType::mono_dimension`] (primitive → tag) and the sema helper
/// `instantiate::args::mono_dimension_in` (class → `i64`) emit,
/// so the two paths can never disagree on the spelling of a dimension.
pub const MONO_DIM_I32: &str = "i32";
/// The unsigned width classes.
///
/// Separate from the signed ones by necessity, not by symmetry: a generic body
/// is instantiated per dimension, and every method whose meaning depends on
/// signedness — `compare`, `sortKey`, `toString`, `indexOf`'s ordering — would
/// otherwise get the body compiled to read its elements as signed. Collapsing
/// `u32` onto `"i32"` would make `ArrayList<u32>` sort four billion below one.
pub const MONO_DIM_U32: &str = "u32";
/// See [`MONO_DIM_U32`].
pub const MONO_DIM_U64: &str = "u64";
/// Mono-dimension tag for 64-bit-wide values (`i64`, and every class
/// id — handle or heap pointer — via `mono_dimension_in`).
pub const MONO_DIM_I64: &str = "i64";
/// Mono-dimension tag for floating-point values (`f32` / `f64`).
pub const MONO_DIM_F64: &str = "f64";
/// Mono-dimension tag for `String` (crosses as `AxleString`).
pub const MONO_DIM_STRING: &str = "string";

impl HirType {
    /// `true` for an array, nullable or of arrays, whose slots hold storage one owner
    /// releases. A counted handle takes a count of its own wherever it goes, and a
    /// text is judged apart: a literal owns nothing.
    pub fn holds_objects_in_slots(&self) -> bool {
        let Some(element) = self.peel_nullable().array_element() else {
            return false;
        };
        let is_an_object = element.can_carry_storage()
            && !element.is_counted_handle()
            && !element.carries_string();
        element.holds_objects_in_slots() || (is_an_object && element.array_element().is_none())
    }

    /// Element type of a bare `HirType::Array { elem, .. }` — returns `None`
    /// for pointer-wrapped arrays and non-array types. Strict match (no
    /// peeling) ; callers that want to look through `HeapOwned<Array<T>>` /
    /// `Borrow<Array<T>>` / … should reach for [`Self::peel_indexable`]
    /// instead.
    ///
    /// Single source of truth for the array-init lowering path which receives a
    /// bare [`HirType::Array`] from the synthesiser and needs the element type
    /// for storage widening.
    pub fn array_element(&self) -> Option<&HirType> {
        match self {
            HirType::Array { elem, .. } => Some(elem),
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

    /// Peel the ownership wrappers — `own T`, `shared T`, `weak T`, `T&` — to
    /// reach the value type underneath. The wrappers carry the same ABI
    /// representation as what they wrap, so the peeled type is what an ABI
    /// dispatcher must route on.
    ///
    /// Stops at `Nullable` and `ArenaRef` (and at every non-wrapper shape):
    /// each has a representation and an identity of its own — the null arm,
    /// arena-scoped identity — so peeling it would lose a distinction the
    /// value still carries.
    ///
    /// The single source of truth for the value-dispatching builtins in codegen
    /// — `hash_key`, `compare` and `sortKey` all route on the peeled type — so
    /// an answer that changed for one of them would send it to the wrong
    /// backend.
    pub fn peel_ownership(&self) -> &HirType {
        match self {
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner) => inner.peel_ownership(),
            // A window is not an ownership layer, but a dispatcher routing on the
            // peeled type wants the integer underneath it.
            HirType::Bounded { base, .. } => base.peel_ownership(),
            HirType::I8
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
            | HirType::Error => self,
        }
    }

    /// ABI mono dimension for stdlib generic FFI mangling — the
    /// **primitive-only** subset that needs no program context.
    ///
    /// Returns:
    ///
    /// - `"i32"` — `i8` / `i16` / `i32` / `Bool` / `Char`.
    /// - `"i64"` — `i64`.
    /// - `"u32"` — `u8` / `u16` / `u32`.
    /// - `"u64"` — `u64`.
    /// - `"f64"` — `f32` / `f64`.
    /// - `"string"` — `String` (crosses as `AxleString`).
    /// - `None` — everything else, **including class / pointer-wrapped
    ///   types**. Every class instance is a 64-bit value at the ABI
    ///   level (handle or heap pointer); the sema-side helper
    ///   `mono_dimension_in(ty)` collapses them onto `Some("i64")`.
    ///
    /// Aggregates (`Array`, `Tuple`, `Range`, `Function`, `Future`, SIMD `Vec`,
    /// `Nullable`) also return `None` — they have no flat ABI representation as
    /// a single FFI slot.
    ///
    /// A `TypeParam` returns `None` too: reaching this method with one is a
    /// sema bug (substitution should have happened first), and `None` surfaces
    /// a diagnostic rather than mangling a nonsense symbol.
    pub fn mono_dimension(&self) -> Option<&'static str> {
        match self {
            HirType::I8 | HirType::I16 | HirType::I32 | HirType::Bool | HirType::Char => {
                Some(MONO_DIM_I32)
            }
            HirType::I64 => Some(MONO_DIM_I64),
            HirType::F32 | HirType::F64 => Some(MONO_DIM_F64),
            HirType::String => Some(MONO_DIM_STRING),
            // A window narrows values, not the dimension the base crosses as.
            HirType::Bounded { base, .. } => base.mono_dimension(),

            // Class types collapse to `"i64"` — an `i64`-handle stdlib class and
            // a heap user class are both 64-bit at the ABI level. This
            // primitive-only method has no program context to confirm a name *is*
            // a class, so it defers that to `mono_dimension_in`, the sole decider.
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..)
            | HirType::User(_)
            | HirType::TraitObject { .. } => None,

            // Structural composites — no flat ABI representation.
            HirType::Unit
            | HirType::Error
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. } => None,

            // Raw pointers have a concrete ABI slot (`i64` / `ptr`),
            // but they are not part of the stdlib-generics mono
            // dimension set today — collections / hashmaps do not
            // instantiate over `ptr<T>`.
            HirType::Ptr(_) => None,

            // Unsigned widths get their own dimensions, not the signed slot of
            // the same width: the dimension keys the mangled symbol, so sharing
            // would compile `ArrayList<u32>` to read its elements as signed.
            HirType::U8 | HirType::U16 | HirType::U32 => Some(MONO_DIM_U32),
            HirType::U64 => Some(MONO_DIM_U64),
            HirType::TypeParam(_) => None,
        }
    }

    /// Storage size in bytes of a primitive type, as codegen lays it
    /// out: `Bool` widens to `i8` (1 B), `Char` is `i32` (4 B), and
    /// every pointer is 8 B on the 64-bit target. `None` for composite
    /// or user types whose size needs the LLVM data layout.
    pub fn storage_size_bytes(&self) -> Option<u64> {
        match self {
            HirType::I8 | HirType::U8 | HirType::Bool => Some(1),
            HirType::I16 | HirType::U16 => Some(2),
            HirType::I32 | HirType::U32 | HirType::F32 | HirType::Char => Some(4),
            HirType::I64 | HirType::U64 | HirType::F64 | HirType::Ptr(_) => Some(8),
            HirType::Bounded { base, .. } => base.storage_size_bytes(),
            // Composite / user / deferred types need the LLVM data
            // layout — the constant-folded size paths skip them.
            HirType::String
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..)
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::Unit
            | HirType::Error
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::TypeParam(_) => None,
        }
    }

    /// Storage size in bits — [`storage_size_bytes`](Self::storage_size_bytes) × 8.
    pub fn storage_bit_width(&self) -> Option<u32> {
        self.storage_size_bytes()
            .and_then(|bytes| u32::try_from(bytes).ok())
            .and_then(|bytes| bytes.checked_mul(8))
    }

    /// Bit width of a machine-integer primitive, or `None` for any other type.
    ///
    /// Unlike [`storage_bit_width`](Self::storage_bit_width) this rejects
    /// `Bool` / `Char` / pointers — callers that need a genuine integer width
    /// (shift-count range, widening direction) use this. One line over
    /// [`int_kind`](Self::int_kind), so the width and the signedness are read
    /// off the same answer and cannot drift apart.
    ///
    /// **A width says nothing about which values fit**: `u64` and `i64` both answer
    /// 64. Whether a cast keeps the value is [`axle_common::IntKind::fits_in`]'s.
    pub fn int_bit_width(&self) -> Option<u32> {
        self.int_kind().map(|k| k.bits())
    }

    /// The two's-complement `INT_MIN` for a signed integer of `width`
    /// bits, as the raw `u64` bit pattern (`1 << (width - 1)`: sign bit
    /// set, all others clear).
    ///
    /// Single source of truth for the signed-division `INT_MIN / -1` overflow
    /// guard — the scalar guard and the lane-wise vector guard both feed this
    /// pattern to `const_int` to build a width-correct `INT_MIN` constant. A
    /// `width` of 64 (or more) yields `1 << 63` without overflowing the shift.
    pub const fn int_min_u64(width: u32) -> u64 {
        if width >= 64 {
            1u64 << 63
        } else {
            1u64 << (width - 1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{ArenaId, TypeId};
    use crate::positions::TypeParamIndex;
    use crate::ty::ArraySize;

    const CLASS: TypeId = TypeId::new(3);
    const STATIC_LEN: u64 = 4;

    #[test]
    fn storage_size_follows_codegen_widening() {
        assert_eq!(HirType::Bool.storage_size_bytes(), Some(1));
        assert_eq!(HirType::Char.storage_size_bytes(), Some(4));
        assert_eq!(HirType::I64.storage_size_bytes(), Some(8));
        assert_eq!(HirType::Ptr(None).storage_size_bytes(), Some(8));
        assert_eq!(HirType::String.storage_size_bytes(), None);
    }

    #[test]
    fn test_holds_objects_in_slots_reads_what_one_slot_owes() {
        let array = |elem: HirType, size: ArraySize| HirType::Array {
            elem: Box::new(elem),
            size,
        };
        let object = || HirType::HeapOwned(Box::new(HirType::User(CLASS)));
        let counted = HirType::HeapShared(Box::new(HirType::User(CLASS)));

        for size in [ArraySize::Dynamic, ArraySize::Static(STATIC_LEN)] {
            assert!(array(object(), size).holds_objects_in_slots());
            assert!(array(HirType::Nullable(Box::new(object())), size).holds_objects_in_slots());
            assert!(array(array(object(), size), size).holds_objects_in_slots());
            assert!(HirType::Nullable(Box::new(array(object(), size))).holds_objects_in_slots());

            assert!(!array(counted.clone(), size).holds_objects_in_slots());
            assert!(!array(HirType::String, size).holds_objects_in_slots());
            assert!(!array(array(HirType::String, size), size).holds_objects_in_slots());
            assert!(!array(HirType::I32, size).holds_objects_in_slots());
        }
        assert!(!object().holds_objects_in_slots());
    }

    #[test]
    fn storage_bit_width_is_bytes_times_eight() {
        assert_eq!(HirType::Bool.storage_bit_width(), Some(8));
        assert_eq!(HirType::Char.storage_bit_width(), Some(32));
        assert_eq!(HirType::Ptr(None).storage_bit_width(), Some(64));
        assert_eq!(HirType::Unit.storage_bit_width(), None);
    }

    #[test]
    fn int_bit_width_rejects_non_integers() {
        assert_eq!(HirType::I8.int_bit_width(), Some(8));
        assert_eq!(HirType::I64.int_bit_width(), Some(64));
        assert_eq!(HirType::Bool.int_bit_width(), None);
        assert_eq!(HirType::Char.int_bit_width(), None);
        assert_eq!(HirType::F64.int_bit_width(), None);
        assert_eq!(HirType::Ptr(None).int_bit_width(), None);
    }

    /// `Char` is physically a 4-byte `i32` at the storage / ABI level
    /// (`storage_size_bytes == 4`, `mono_dimension == "i32"`) yet is
    /// **not** an arithmetic integer (`is_integer == false`,
    /// `int_bit_width == None`). This split is the load-bearing
    /// invariant `const_fold` and `assignability` widening rely on;
    /// collapsing the two would let a `Char` be folded out of range or
    /// widened as an integer with no diagnostic.
    #[test]
    fn char_is_storage_int_but_not_arithmetic_int() {
        assert_eq!(HirType::Char.storage_size_bytes(), Some(4));
        assert_eq!(HirType::Char.mono_dimension(), Some("i32"));
        assert!(!HirType::Char.is_integer());
        assert!(!HirType::Char.is_numeric());
        assert_eq!(HirType::Char.int_bit_width(), None);
    }

    #[test]
    fn test_mono_dimension_narrow_signed_bool_and_char_share_the_i32_slot() {
        for ty in [
            HirType::I8,
            HirType::I16,
            HirType::I32,
            HirType::Bool,
            HirType::Char,
        ] {
            assert_eq!(ty.mono_dimension(), Some(MONO_DIM_I32), "{ty:?}");
        }
    }

    #[test]
    fn test_mono_dimension_i64_floats_and_string_have_their_own_slots() {
        assert_eq!(HirType::I64.mono_dimension(), Some(MONO_DIM_I64));
        assert_eq!(HirType::F32.mono_dimension(), Some(MONO_DIM_F64));
        assert_eq!(HirType::F64.mono_dimension(), Some(MONO_DIM_F64));
        assert_eq!(HirType::String.mono_dimension(), Some(MONO_DIM_STRING));
    }

    /// A class instance is 64 bits at the ABI, but only the program knows which names
    /// are classes, so the primitive-only answer is `None` for each of them.
    #[test]
    fn test_mono_dimension_class_and_pointer_wrappers_defer_to_program_context() {
        for ty in [
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirType::HeapShared(Box::new(HirType::I32)),
            HirType::HeapWeak(Box::new(HirType::I32)),
            HirType::Borrow(Box::new(HirType::I32)),
            HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0)),
            HirType::User(CLASS),
        ] {
            assert_eq!(ty.mono_dimension(), None, "{ty:?}");
        }
    }

    #[test]
    fn test_mono_dimension_aggregates_and_raw_pointers_have_no_flat_slot() {
        for ty in [
            HirType::Unit,
            HirType::Error,
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirType::Tuple(vec![HirType::I32].into()),
            HirType::Future(Box::new(HirType::I32)),
            HirType::Nullable(Box::new(HirType::I32)),
            HirType::Range(Box::new(HirType::I32)),
            HirType::Vec {
                elem: Box::new(HirType::F32),
                lanes: 4,
            },
            HirType::Ptr(None),
            HirType::TypeParam(TypeParamIndex::new(0)),
        ] {
            assert_eq!(ty.mono_dimension(), None, "{ty:?}");
        }
    }

    #[test]
    fn test_storage_size_bytes_each_scalar_width_matches_its_bit_count() {
        assert_eq!(HirType::I8.storage_size_bytes(), Some(1));
        assert_eq!(HirType::U8.storage_size_bytes(), Some(1));
        assert_eq!(HirType::I16.storage_size_bytes(), Some(2));
        assert_eq!(HirType::U16.storage_size_bytes(), Some(2));
        assert_eq!(HirType::I32.storage_size_bytes(), Some(4));
        assert_eq!(HirType::U32.storage_size_bytes(), Some(4));
        assert_eq!(HirType::F32.storage_size_bytes(), Some(4));
        assert_eq!(HirType::I64.storage_size_bytes(), Some(8));
        assert_eq!(HirType::U64.storage_size_bytes(), Some(8));
        assert_eq!(HirType::F64.storage_size_bytes(), Some(8));
    }

    /// A user type's size depends on its field layout, which the HIR type alone does
    /// not carry, so every structural and user shape answers `None` here.
    #[test]
    fn test_storage_size_bytes_aggregates_and_user_types_need_the_data_layout() {
        for ty in [
            HirType::User(CLASS),
            HirType::Unit,
            HirType::Error,
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Static(STATIC_LEN),
            },
            HirType::Tuple(vec![HirType::I32].into()),
            HirType::Nullable(Box::new(HirType::I32)),
            HirType::Range(Box::new(HirType::I32)),
            HirType::TypeParam(TypeParamIndex::new(0)),
        ] {
            assert_eq!(ty.storage_size_bytes(), None, "{ty:?}");
        }
    }

    /// The sign bit of a `width`-bit two's-complement integer is the only bit set in
    /// its `INT_MIN`, so the expected patterns are exact powers of two.
    #[test]
    fn test_int_min_u64_sets_only_the_sign_bit_of_its_width() {
        assert_eq!(HirType::int_min_u64(8), 1u64 << 7);
        assert_eq!(HirType::int_min_u64(16), 1u64 << 15);
        assert_eq!(HirType::int_min_u64(32), 1u64 << 31);
        assert_eq!(HirType::int_min_u64(64), 1u64 << 63);
    }

    /// Widths at or beyond the register width must not shift past bit 63, which would
    /// overflow; they saturate to the top bit instead.
    #[test]
    fn test_int_min_u64_at_or_beyond_sixty_four_bits_is_the_top_bit() {
        assert_eq!(HirType::int_min_u64(128), 1u64 << 63);
    }

    #[test]
    fn test_peel_ownership_strips_every_owning_and_borrow_wrapper() {
        let wrapped = HirType::HeapOwned(Box::new(HirType::HeapShared(Box::new(
            HirType::HeapWeak(Box::new(HirType::Borrow(Box::new(HirType::I32)))),
        ))));
        assert_eq!(wrapped.peel_ownership(), &HirType::I32);
    }

    /// Peeling stops at a nullable and at an arena reference, because each carries a
    /// representation of its own that peeling would erase.
    #[test]
    fn test_peel_ownership_stops_at_nullable_and_arena_refs() {
        let nullable = HirType::Nullable(Box::new(HirType::I32));
        let owned_nullable = HirType::HeapOwned(Box::new(nullable.clone()));
        assert_eq!(owned_nullable.peel_ownership(), &nullable);

        let arena = HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0));
        assert_eq!(arena.peel_ownership(), &arena);
    }

    #[test]
    fn test_array_element_answers_for_a_bare_array_of_either_size() {
        let dynamic = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        };
        let fixed = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(STATIC_LEN),
        };
        assert_eq!(dynamic.array_element(), Some(&HirType::I32));
        assert_eq!(fixed.array_element(), Some(&HirType::I32));
    }

    /// Strict on purpose: a pointer to an array is not an array, and callers that want
    /// to see through the wrapper call `peel_indexable` instead.
    #[test]
    fn test_array_element_refuses_a_wrapped_array_and_non_arrays() {
        let array = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        };
        assert_eq!(
            HirType::HeapOwned(Box::new(array.clone())).array_element(),
            None
        );
        assert_eq!(HirType::Nullable(Box::new(array)).array_element(), None);
        assert_eq!(HirType::I32.array_element(), None);
    }
}
