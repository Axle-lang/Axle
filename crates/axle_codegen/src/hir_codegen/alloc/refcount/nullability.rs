//! Static-nullability classification for a `RefcountInc` / `RefcountDec`
//! operand — read-only projection of `HirType`, no IR emission.
//!
//! `HirType::is_nonnull_pointer` is the single existing SSOT predicate
//! for "this type's pointer is never null": it already backs the
//! `nonnull` LLVM parameter attribute and the `!nonnull` load metadata
//! (see `.claude/docs/memory/runtime/abi-attributes.md`). `HeapShared(T)`
//! is one of the pointer wrappers Axle's ownership rules prove non-null;
//! `Nullable(_)` (including a `Weak::upgrade` result, typed
//! `Nullable<Shared<T>>`) is the one shape that is not. This module reads
//! that predicate at an inc/dec site — a type check, never a
//! `match &kind` shape re-derivation (CONV-001).

use axle_hir::HirType;

/// Whether an inc/dec operand's runtime pointer needs the guarded
/// `is_null` branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum PointerNullability {
    /// The operand's static type proves it is never null — the guarded
    /// `is_null` branch is skipped.
    ProvenNonNull,
    /// The operand may be null at runtime — the guarded branch is kept.
    MaybeNull,
}

impl PointerNullability {
    /// Classify an inc/dec operand from its static `HirType`.
    pub(in crate::hir_codegen) fn of(ty: &HirType) -> Self {
        if ty.is_nonnull_pointer() {
            Self::ProvenNonNull
        } else {
            Self::MaybeNull
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plain `HeapShared(T)` (never `Nullable`) classifies as provably
    /// non-null — the elision path.
    #[test]
    fn test_of_heap_shared_is_proven_non_null() {
        let ty = HirType::HeapShared(Box::new(HirType::I32));
        assert_eq!(
            PointerNullability::of(&ty),
            PointerNullability::ProvenNonNull
        );
    }

    /// `Nullable<Shared<T>>` — the `Weak::upgrade` result shape — keeps the
    /// runtime guard.
    #[test]
    fn test_of_nullable_shared_is_maybe_null() {
        let ty = HirType::Nullable(Box::new(HirType::HeapShared(Box::new(HirType::I32))));
        assert_eq!(PointerNullability::of(&ty), PointerNullability::MaybeNull);
    }
}
