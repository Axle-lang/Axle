//! The predicate E0740 actually needs: *does leaving this field at zero
//! hand the rest of the compiler a live pointer that is not there?*
//!
//! A constructor that does not assign every field makes `ctor_inits_all`
//! false, and the object is zero-initialised. For some field types that is
//! harmless (an `i32` starts at 0, a `Nullable<T>` starts null and the
//! language says so). For others the zero word is read back as a pointer:
//! the synthesised destructor frees it, an access dereferences it, and the
//! program segfaults on an address the type system promised was valid.
//!
//! This is deliberately **not** [`HirType::is_nonnull_pointer`]. That
//! predicate answers a different question — "may codegen attach the LLVM
//! `nonnull` attribute to this load?" — and excludes `String` and
//! `Array` because their values carry a header rather than an ABI-level
//! non-null guarantee. Reusing it made E0740 miss exactly the two field
//! shapes whose zero value the synthesised destructor dereferences
//! (`StringFree` / `DropArray` on a null base pointer).
//!
//! The classification belongs next to the other `HirType` predicates in
//! `axle_hir::ty::classify`; it lives here while the check is the only
//! consumer, and moves there when a second one appears.

use axle_hir::{ArraySize, HirType};

/// `true` when a zero-initialised field of this type is a pointer the
/// rest of the compiler treats as live — the destructor releases it, an
/// access dereferences it — so the constructor must assign it on every
/// path that completes construction.
///
/// Enumerated with no `_` arm: a new `HirType` variant must be classified
/// here rather than silently defaulting to "safe to leave null", which is
/// the direction that segfaults.
pub(super) fn zero_init_is_a_dangling_owner(ty: &HirType) -> bool {
    match ty {
        // Owning / borrowing pointer wrappers: the zero word is a null
        // object header. `RefcountDec` / `WeakDec` / `DropOwnedObject`
        // read through it at teardown, and every field access
        // dereferences it. `Borrow` and `ArenaRef` are not released at
        // teardown, but they are still dereferenced on read and their
        // type states they are never null.
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::ArenaRef(..) => true,
        // A `string` field's zero value is a null character buffer: the
        // synthesised destructor emits a `StringFree` over it, and any
        // read (length, index, concat) dereferences it.
        HirType::String => true,
        // A dynamic `T[]` field's zero value is a null base pointer: the
        // synthesised destructor emits a `DropArray` / `FreeArray`, which
        // reads the allocation header that sits *before* that pointer.
        // A static `T[N]` is inline storage the object already owns — its
        // zero value is N zeroed elements, which is what construction does.
        HirType::Array { size, .. } => matches!(size, ArraySize::Dynamic),
        // `Nullable<T>` is the type that says "this may be absent"; null
        // is its legitimate zero value and every consumer narrows before
        // dereferencing.
        HirType::Nullable(_) => false,
        // A raw `T*` carries no ownership and no non-null promise — it is
        // only reachable inside `unsafe`, which owns its own contract.
        HirType::Ptr(_) => false,
        // Handles (`Task` / `Future`) and closure values are integers /
        // by-value pairs whose zero is inert until used, and a by-value
        // `User` / `Tuple` / `Vec` / struct field is storage this object
        // owns inline — zeroing it is exactly what construction does.
        HirType::Task(_)
        | HirType::Future(_)
        | HirType::Function(_)
        | HirType::User(_)
        | HirType::Tuple(_)
        | HirType::Vec { .. }
        | HirType::Range(_) => false,
        // Scalars, `Unit`, an unresolved type parameter, and the error
        // sentinel: no pointer, nothing to dereference.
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
        | HirType::TypeParam(_)
        | HirType::Error => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::TypeId;

    use super::*;

    fn owned() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))))
    }

    #[test]
    fn test_zero_init_is_a_dangling_owner_covers_the_heap_wrappers() {
        assert!(zero_init_is_a_dangling_owner(&owned()));
        assert!(zero_init_is_a_dangling_owner(&HirType::HeapShared(
            Box::new(HirType::I32)
        )));
        assert!(zero_init_is_a_dangling_owner(&HirType::HeapWeak(Box::new(
            HirType::I32
        ))));
    }

    /// The two shapes `is_nonnull_pointer` excludes and this predicate
    /// includes — the whole reason it exists. A `string` / `T[]` field
    /// left at zero is freed through a null base pointer at teardown.
    #[test]
    fn test_zero_init_is_a_dangling_owner_covers_string_and_array() {
        assert!(zero_init_is_a_dangling_owner(&HirType::String));
        assert!(zero_init_is_a_dangling_owner(&HirType::Array {
            elem: Box::new(HirType::I8),
            size: ArraySize::Dynamic,
        }));
        assert!(
            !HirType::String.is_nonnull_pointer(),
            "the ABI predicate deliberately excludes them; this one must not"
        );
    }

    /// A fixed-size field is storage inside the object: there is no base
    /// pointer, so nothing is freed or dereferenced through it and the
    /// constructor owes it no assignment.
    #[test]
    fn test_zero_init_is_a_dangling_owner_accepts_a_static_array_field() {
        assert!(!zero_init_is_a_dangling_owner(&HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Static(64),
        }));
    }

    #[test]
    fn test_zero_init_is_a_dangling_owner_accepts_a_nullable_or_scalar_field() {
        assert!(!zero_init_is_a_dangling_owner(&HirType::Nullable(
            Box::new(owned())
        )));
        assert!(!zero_init_is_a_dangling_owner(&HirType::I32));
        assert!(!zero_init_is_a_dangling_owner(&HirType::User(TypeId::new(
            1
        ))));
    }
}
