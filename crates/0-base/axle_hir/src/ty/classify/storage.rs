//! Storage-shape classification of [`HirType`]: arrays, handles, and whether a
//! value fits one SSA register.
//!
//! Entry invariant: a fully-resolved type. Exit invariant: exhaustive matches,
//! so a new variant must be classified before the crate compiles.

use crate::ty::{ArraySize, HirType};

impl HirType {
    /// `true` for an array of either kind — inline `T[N]` or heap `T[]`.
    ///
    /// The two halves are [`is_static_array`](Self::is_static_array) and
    /// [`is_dynamic_array`](Self::is_dynamic_array); ask this one where
    /// the storage does not matter, such as recognising an indexable
    /// operand.
    pub fn is_array(&self) -> bool {
        matches!(self, HirType::Array { .. })
    }

    /// `true` for the `Future<T>` handle. A `Thread` is a concurrency handle
    /// too but is a class, not this wrapper: it is a `HirType::User`, and the
    /// consumers of this predicate are asking about the wrapper.
    ///
    /// A `Future<T>` is an `i64` in the handle space: copied like a scalar,
    /// consumed once (`await`), and owning nothing the type itself has to
    /// release.
    pub fn is_future_handle(&self) -> bool {
        matches!(self, HirType::Future(_))
    }

    /// `true` for a buffer whose elements are scalars — it carries no pointer to
    /// anything, so what it holds can name no other allocation.
    pub fn is_scalar_buffer(&self) -> bool {
        match self {
            HirType::Array {
                elem,
                size: ArraySize::Dynamic,
            }
            | HirType::HeapOwned(elem) => elem.is_value_primitive(),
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
            | HirType::HeapShared(_)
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
            | HirType::Error => false,
        }
    }
    /// `true` for a dynamic array (`T[]`) — a heap buffer with a
    /// runtime length, carrying the `[ capacity | length ]` header.
    /// Distinct from a static `T[N]` (inline, no header). Read where
    /// codegen must single out the header-bearing buffers: the
    /// header-base recovery on `free`, the runtime bounds guard.
    pub fn is_dynamic_array(&self) -> bool {
        match self {
            HirType::Array { size, .. } => {
                matches!(size, ArraySize::Dynamic)
            }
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
            | HirType::Error => false,
        }
    }
    /// `true` for a static array (`T[N]`) — a fixed-size buffer that
    /// sits inline in its parent storage with no runtime length header.
    /// Twin of [`is_dynamic_array`](Self::is_dynamic_array): read where
    /// codegen must single out the inline buffers that use a typed
    /// `[N x T]` GEP shape and cross the ABI as an opaque pointer (a
    /// static array param), as opposed to the header-bearing dynamic
    /// `T[]`.
    pub fn is_static_array(&self) -> bool {
        match self {
            HirType::Array { size, .. } => {
                matches!(size, ArraySize::Static(_))
            }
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
            | HirType::Error => false,
        }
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
            size: ArraySize::Static(n),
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
        match self {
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
            | HirType::Error
            | HirType::String
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..)
            | HirType::Nullable(_)
            | HirType::Ptr(_) => true,
            HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_) => false,
        }
    }
    /// `true` when a value of this type rides the uniform `i64` **handle
    /// slot** the concurrency thunk widens into and `await` narrows back
    /// out of — the round-trip set `spawn` / `await` rest on.
    ///
    /// Single source of truth for that set: sema's `hir_checks::async_check`
    /// raises E0729 off it and codegen projects it onto its widen / narrow
    /// arms. A type admitted here with no codegen arm is a program the gate
    /// cleared and codegen refused with an internal error. Each refused shape
    /// has no defined `i64` transport.
    ///
    /// Not [`fits_in_ssa_value`](Self::fits_in_ssa_value): a `Nullable` fits a
    /// register yet no handle carries it, while an `Array` rides a handle yet
    /// needs an alloca.
    pub fn is_handle_portable(&self) -> bool {
        match self {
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
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::ArenaRef(..)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Tuple(_)
            | HirType::Array { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. } => true,
            HirType::Vec { .. }
            | HirType::Function(_)
            | HirType::Range(_)
            | HirType::Nullable(_)
            | HirType::Future(_)
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }
}
