//! Type predicates and ABI-dimension classification on [`HirType`].

use super::HirType;
use crate::TypeId;

impl HirType {
    /// Peel pointer / nullable / arena wrappers down to the
    /// underlying class id, if any. Returns `None` for primitives,
    /// tuples, arrays, function types, … — surfaces a "this isn't
    /// a class shape" without the caller doing the match itself.
    pub fn peel_class_id(&self) -> Option<TypeId> {
        match self {
            HirType::User(id) => Some(*id),
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner) => inner.peel_class_id(),
            HirType::ArenaRef(inner, _) => inner.peel_class_id(),
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            | HirType::Unit
            | HirType::Error
            | HirType::String
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::AsyncFuture(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::Ptr(_)
            | HirType::TypeParam(_) => None,
        }
    }

    /// `true` for any signed integer primitive.
    pub fn is_integer(&self) -> bool {
        matches!(
            self,
            HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64
        )
    }

    /// `true` for `f32` or `f64`.
    pub fn is_float(&self) -> bool {
        matches!(self, HirType::F32 | HirType::F64)
    }

    /// `true` if the type is numeric (integer or float).
    pub fn is_numeric(&self) -> bool {
        self.is_integer() || self.is_float()
    }

    /// `true` for `Bool`.
    pub fn is_bool(&self) -> bool {
        matches!(self, HirType::Bool)
    }

    /// `true` for `String`.
    pub fn is_string(&self) -> bool {
        matches!(self, HirType::String)
    }

    /// Element type of a bare `HirType::Array { elem, .. }` — returns
    /// `None` for pointer-wrapped arrays and non-array types. Strict
    /// match (no peeling) ; callers that want to look through
    /// `HeapOwned<Array<T>>` / `Borrow<Array<T>>` / … should reach
    /// for [`Self::peel_indexable`] instead. Single source of truth
    /// for the array-init lowering path which receives a bare
    /// `HirType::Array` from the synthesiser and needs the element
    /// type for storage widening.
    pub fn array_element(&self) -> Option<&HirType> {
        match self {
            HirType::Array { elem, .. } => Some(elem),
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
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
            | HirType::AsyncFuture(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TypeParam(_)
            | HirType::Error => None,
        }
    }

    /// Peel `HeapOwned` / `HeapShared` / `Borrow` ownership wrappers
    /// to reach the value at the bottom — the canonical "hash key"
    /// shape (`hash(HeapOwned<User(_)>) == hash(User(_))`). Stops
    /// at `Nullable` / `ArenaRef` / primitives ; both have distinct
    /// hash semantics from the bare class (Nullable's `None` arm,
    /// arena-scoped identity for ArenaRef). Single source of truth
    /// for the `hash(key)` builtin's type dispatcher in codegen.
    pub fn peel_hash_key(&self) -> &HirType {
        match self {
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner) => inner.peel_hash_key(),
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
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
            | HirType::AsyncFuture(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TypeParam(_)
            | HirType::Error => self,
        }
    }

    /// `true` when `self` lowers to an LLVM pointer Axle's ownership
    /// rules prove is never null. The four owning / borrowing pointer
    /// wrappers qualify; `Nullable<T>` and non-pointer primitives do
    /// not. Single source of truth for the `nonnull` LLVM attribute
    /// (parameters) and the `!nonnull` load-instruction metadata.
    pub fn is_nonnull_pointer(&self) -> bool {
        matches!(
            self,
            HirType::HeapOwned(_)
                | HirType::HeapShared(_)
                | HirType::HeapWeak(_)
                | HirType::Borrow(_)
                | HirType::ArenaRef(_, _)
        )
    }

    /// Scalar types passed by value with no aliasing potential —
    /// integers, floats, chars, booleans, `Unit`, and the `Error`
    /// sentinel. A callee receiving one of these cannot reach a
    /// caller-visible address through the argument.
    pub fn is_by_value_scalar(&self) -> bool {
        matches!(
            self,
            HirType::I8
                | HirType::I16
                | HirType::I32
                | HirType::I64
                | HirType::F32
                | HirType::F64
                | HirType::Bool
                | HirType::Char
                | HirType::Unit
                | HirType::Error
        )
    }

    /// ABI mono dimension for stdlib generic FFI mangling — the
    /// **primitive-only** subset that needs no program context.
    ///
    /// Returns:
    ///
    /// - `"i32"` — `i8` / `i16` / `i32` / `Bool` / `Char`.
    /// - `"i64"` — `i64`.
    /// - `"f64"` — `f32` / `f64`.
    /// - `"string"` — `String` (crosses as `AxleString`).
    /// - `None` — everything else, **including class / pointer-wrapped
    ///   types**. Every class instance is a 64-bit value at the ABI
    ///   level (handle or heap pointer); the sema-side helper
    ///   `mono_dimension_in(ty)` collapses them onto `Some("i64")`.
    ///
    /// Aggregates (`Array`, `Tuple`, `Range`, `Function`, `Future`,
    /// SIMD `Vec`, `Nullable`) also return `None` — they have no
    /// flat ABI representation as a single FFI slot. A `TypeParam`
    /// returns `None` too: reaching this method with one is a sema
    /// bug (substitution should have happened first), and `None`
    /// surfaces a diagnostic rather than mangling a nonsense
    /// symbol.
    pub fn mono_dimension(&self) -> Option<&'static str> {
        match self {
            HirType::I8 | HirType::I16 | HirType::I32 | HirType::Bool | HirType::Char => {
                Some("i32")
            }
            HirType::I64 => Some("i64"),
            HirType::F32 | HirType::F64 => Some("f64"),
            HirType::String => Some("string"),
            // Class types need program context — they collapse to
            // `"i32"` (stdlib handle classes) or `"i64"` (heap-
            // allocated user classes carried as 8-byte pointers).
            // Without context we can't distinguish; defer to the
            // sema helper.
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..)
            | HirType::User(_) => None,
            // Structural composites — no flat ABI representation.
            HirType::Unit
            | HirType::Error
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::AsyncFuture(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. } => None,
            // Raw pointers have a concrete ABI slot (`i64` / `ptr`),
            // but they are not part of the stdlib-generics mono
            // dimension set today — collections / hashmaps do not
            // instantiate over `ptr<T>`.
            HirType::Ptr(_) => None,
            HirType::TypeParam(_) => None,
        }
    }

    /// `true` for any of the memory-aware pointer variants.
    pub fn is_pointer_like(&self) -> bool {
        matches!(
            self,
            HirType::ArenaRef(..)
                | HirType::HeapOwned(_)
                | HirType::HeapShared(_)
                | HirType::HeapWeak(_)
                | HirType::Borrow(_)
        )
    }

    /// `true` for types that carry a freeable heap allocation —
    /// the [`is_pointer_like`] set plus `Array<T>` (lowered as
    /// `malloc<T>(n)`) and the raw `ptr` type (libc bindings).
    /// `String` is deliberately excluded: it owns its buffer
    /// through the `AxleString` ABI and is freed by
    /// `axle_string_free` at scope exit, not by user `free(...)`.
    ///
    /// Distinct from `is_pointer_like` because the latter is also
    /// queried by ownership / borrow checks that have stricter
    /// semantics — accepting `Array` there would let it appear in
    /// `own<T>` slots where the analysis isn't ready to track it.
    pub fn is_freeable(&self) -> bool {
        self.is_pointer_like() || matches!(self, HirType::Array { .. } | HirType::Ptr(_))
    }

    /// `true` for a dynamic array (`T[]`) — a heap buffer with a
    /// runtime length, carrying the `[ capacity | length ]` header.
    /// Distinct from a static `T[N]` (inline, no header). Read where
    /// codegen must single out the header-bearing buffers: the
    /// header-base recovery on `free`, the runtime bounds guard.
    pub fn is_dynamic_array(&self) -> bool {
        matches!(
            self,
            HirType::Array {
                size: crate::ty::ArraySize::Dynamic,
                ..
            }
        )
    }

    /// The compile-time element count of a static array (`T[N]`), or
    /// `None` for a dynamic array / non-array. Lets codegen read the
    /// guard length without re-matching the `Array { Static(n) }` shape.
    pub fn static_array_len(&self) -> Option<u64> {
        // `if let` rather than a `match … { _ => None }`: this crate
        // denies `clippy::wildcard_enum_match_arm`, so a wildcard arm
        // over `HirType` fails the lint. The single-pattern `if let`
        // extracts the `Static(n)` payload without a wildcard.
        if let HirType::Array {
            size: crate::ty::ArraySize::Static(n),
            ..
        } = self
        {
            Some(*n)
        } else {
            None
        }
    }

    /// `true` for HIR types whose runtime representation is a single
    /// SSA value at the LLVM level — scalars (integers, floats, bool,
    /// char, unit), `String`, the pointer-like wrappers
    /// (`HeapOwned<T>`, `HeapShared<T>`, `Borrow<T>`, `ArenaRef<T>`),
    /// and `Nullable<T>`. Aggregate shapes (`Array`, user `struct` /
    /// `class` by value, `Tuple`, `Range`) require an alloca for
    /// addressable storage and do not fit.
    ///
    /// Used by sema's `slot_class` analysis to decide between
    /// `SlotClass::Direct` and `SlotClass::Alloca`.
    pub fn fits_in_ssa_value(&self) -> bool {
        matches!(
            self,
            HirType::I8
                | HirType::I16
                | HirType::I32
                | HirType::I64
                | HirType::F32
                | HirType::F64
                | HirType::Bool
                | HirType::Char
                | HirType::Unit
                | HirType::Error
                | HirType::String
                | HirType::HeapOwned(_)
                | HirType::HeapShared(_)
                | HirType::HeapWeak(_)
                | HirType::Borrow(_)
                | HirType::ArenaRef(..)
                | HirType::Nullable(_)
                | HirType::Ptr(_)
        )
    }

    /// Storage size in bytes of a primitive type, as codegen lays it
    /// out: `Bool` widens to `i8` (1 B), `Char` is `i32` (4 B), and
    /// every pointer is 8 B on the 64-bit target. `None` for composite
    /// or user types whose size needs the LLVM data layout.
    pub fn storage_size_bytes(&self) -> Option<u64> {
        match self {
            HirType::I8 | HirType::Bool => Some(1),
            HirType::I16 => Some(2),
            HirType::I32 | HirType::F32 | HirType::Char => Some(4),
            HirType::I64 | HirType::F64 | HirType::Ptr(_) => Some(8),
            // Composite / user / deferred types need the LLVM data
            // layout — the constant-folded size paths skip them.
            HirType::String
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..)
            | HirType::User(_)
            | HirType::Unit
            | HirType::Error
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::AsyncFuture(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::TypeParam(_) => None,
        }
    }

    /// Storage size in bits — [`storage_size_bytes`](Self::storage_size_bytes) × 8.
    pub fn storage_bit_width(&self) -> Option<u32> {
        self.storage_size_bytes().map(|b| b as u32 * 8)
    }

    /// Bit width of a signed-integer primitive (`i8`..`i64`), or `None`
    /// for any other type. Unlike [`storage_bit_width`](Self::storage_bit_width)
    /// this rejects `Bool` / `Char` / pointers — callers that need a
    /// genuine integer width (shift-count range, widening direction)
    /// use this.
    pub fn int_bit_width(&self) -> Option<u32> {
        match self {
            HirType::I8 => Some(8),
            HirType::I16 => Some(16),
            HirType::I32 => Some(32),
            HirType::I64 => Some(64),
            HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            | HirType::String
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..)
            | HirType::User(_)
            | HirType::Unit
            | HirType::Error
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::AsyncFuture(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::Ptr(_)
            | HirType::TypeParam(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_size_follows_codegen_widening() {
        assert_eq!(HirType::Bool.storage_size_bytes(), Some(1));
        assert_eq!(HirType::Char.storage_size_bytes(), Some(4));
        assert_eq!(HirType::I64.storage_size_bytes(), Some(8));
        assert_eq!(HirType::Ptr(None).storage_size_bytes(), Some(8));
        assert_eq!(HirType::String.storage_size_bytes(), None);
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
}
