//! Is this local type a single heap object freed at its raw pointer?
//!
//! # Pipeline role
//!
//! One classification, read by three consumers that must not disagree: the
//! registration side (`walk::decl`, `own_params`) asks whether a binding owes
//! a `DropOwnedObject` at all, and the emission side (`emit_dec`) asks the same
//! question plus whether the free is null-guarded. Split out so the answer has
//! a single home — two copies of "what counts as a drop-owned object" is a
//! binding registered under one reading and emitted under the other.
//!
//! # Entry / exit invariants
//!
//! Entry: `ty` is the binding's post-lowering `HirType`, so the allocation tier
//! is already decided. Exit: `None` means this shape is released by another
//! path (refcounted, array, stack), never "owed but unclassified".

use axle_hir::HirType;

/// `true` for a single heap object that scope-exit cleanup must
/// `dtor`-then-`free`: a `HeapOwned<T>` (e.g. `new T()`) or a
/// `Nullable<HeapOwned<T>>` (the value `Shared::try_unwrap` recovers).
/// Unlike `T[]` it carries no `[capacity|length]` header, so it is freed
/// at the raw pointer. `HeapShared` (refcounted) and arrays are handled
/// by their own paths.
pub(in super::super) fn is_drop_owned_object(ty: &HirType) -> bool {
    drop_owned_object_nullable(ty).is_some()
}

/// The `nullable` teardown flag for a drop-owned heap object, or `None`
/// when `ty` is not one. `Some(false)` for a plain `HeapOwned<T>`;
/// `Some(true)` for a `Nullable<HeapOwned<T>>` (the value
/// `Shared::try_unwrap` recovers, whose free is guarded by a null
/// check). One classification consumed by both the registration side
/// ([`is_drop_owned_object`]) and the emission side (`emit_dec`), so the
/// two phases cannot disagree on what counts as a drop-owned object.
pub(in super::super) fn drop_owned_object_nullable(ty: &HirType) -> Option<bool> {
    match ty {
        HirType::HeapOwned(_) => Some(false),
        HirType::Nullable(inner) if matches!(inner.as_ref(), HirType::HeapOwned(_)) => Some(true),
        _ => None,
    }
}
