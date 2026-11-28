//! Pointer classification of [`HirType`]: which types lower to a non-null
//! pointer, which hold a buffer address in their slot, and what alignment a
//! loaded pointer may state.
//!
//! Entry invariant: a fully-resolved type. Exit invariant: exhaustive matches,
//! so a new pointer-shaped variant must be classified before the crate compiles.

use crate::expr::ProvenAlign;
use crate::ty::HirType;

impl HirType {
    /// `true` when `self` lowers to an LLVM pointer Axle's ownership
    /// rules prove is never null. The five owning / borrowing pointer
    /// wrappers qualify; `Nullable<T>` and non-pointer primitives do
    /// not. Single source of truth for the `nonnull` LLVM attribute
    /// (parameters) and the `!nonnull` load-instruction metadata.
    pub fn is_nonnull_pointer(&self) -> bool {
        match self {
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..) => true,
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
    /// A `ptr<T>` — the one pointer whose pointee type is a *reading* of the
    /// bytes rather than a claim about them.
    ///
    /// Every other pointer-shaped type names what it points at and cannot be
    /// re-pointed at another pointee without going through this one. That
    /// makes this the type an access may not promise anything about: the
    /// alias metadata reads it (`axle_codegen`'s `!tbaa`), and a promise
    /// stamped on a reinterpreting access is a store the optimiser may drop.
    pub fn is_raw_pointer(&self) -> bool {
        matches!(self, HirType::Ptr(_))
    }

    /// `true` for any of the memory-aware pointer variants.
    ///
    /// Includes `HeapWeak` (a weak reference *is* a non-null pointer for
    /// indexing / `nonnull` purposes). The `drop` gate does **not**
    /// route through here — see [`is_freeable`](Self::is_freeable), which
    /// excludes `HeapWeak` because a weak view must never be freed.
    ///
    /// Enumerated (no `matches!`) so a new pointer variant breaks
    /// compilation here and is classified explicitly.
    pub fn is_pointer_like(&self) -> bool {
        match self {
            HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_) => true,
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
    /// `true` when a binding of this type keeps its **buffer address in
    /// its own storage slot**, so an indexing GEP must load the slot
    /// first and walk the loaded pointer.
    ///
    /// The distinction is not cosmetic: for an inline `T[N]` the alloca
    /// *is* the buffer, while for every type here the alloca holds a
    /// pointer *to* it. GEPing the slot directly in the second case
    /// walks the stack-resident pointer instead of the buffer, and the
    /// corruption only shows once an index ≥ 1 is written.
    ///
    /// Deliberately wider than [`is_pointer_like`](Self::is_pointer_like),
    /// which answers a different question — whether the value is an
    /// owning/borrowing reference for refcount and null purposes, and
    /// which a raw `ptr<T>` is not. Storage layout and ownership are
    /// separate facts; one predicate cannot carry both.
    pub fn slot_holds_buffer_pointer(&self) -> bool {
        self.is_pointer_like() || self.is_dynamic_array() || matches!(self, HirType::Ptr(Some(_)))
    }
    /// The alignment, in bytes, of the address a loaded value of this type
    /// holds — what `!align` may state on that load — or `None` when the
    /// type's pointers promise nothing beyond their pointee's own alignment.
    ///
    /// The alignment is a [`ProvenAlign`], the same carrier a raw access uses
    /// for the alignment sema proved for its address: the value is a power of
    /// two bounded by the allocation alignment, and a bare `u32` would admit
    /// widths no allocator guarantees.
    ///
    /// `!align` is a claim about the address the loaded pointer *holds*, not
    /// about the slot it was read from. Only a `Shared` handle earns it: the
    /// payload follows a header in a block the shared allocator aligns to
    /// `axle_common::limits::ALLOCATION_ALIGN`, so the handle is a multiple of it
    /// whatever the payload type asks for. Every other pointer kind can address
    /// storage placed at its own ABI alignment only: an arena object is
    /// bump-placed at its class alignment, an inlined child sits at an offset
    /// inside its parent, a stack object is an alloca, and a string handle may
    /// address a literal or a foreign buffer.
    ///
    /// A `T | null` over a pointer inherits the inner decision (null satisfies
    /// any alignment); over a value it is a tagged aggregate, on which the
    /// verifier rejects `!align`.
    pub fn loaded_pointer_alignment(&self) -> Option<ProvenAlign> {
        match self {
            HirType::HeapShared(_) => Some(ProvenAlign::Sixteen),
            HirType::Nullable(inner) if !inner.is_tagged_nullable_inner() => {
                inner.loaded_pointer_alignment()
            }
            HirType::Nullable(_)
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
            | HirType::HeapOwned(_)
            | HirType::HeapWeak(_)
            | HirType::ArenaRef(..)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Tuple(_)
            | HirType::Array { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::Vec { .. }
            | HirType::Function(_)
            | HirType::Range(_)
            | HirType::Future(_)
            | HirType::TypeParam(_)
            | HirType::Error => None,
        }
    }
}
