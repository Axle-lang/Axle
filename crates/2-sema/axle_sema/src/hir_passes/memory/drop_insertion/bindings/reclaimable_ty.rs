//! Which local types a reclaim releases outright — the type half of
//! `local_reclaim`'s eligibility.
//!
//! Split from the flow half because it is a different question: this one is
//! asked of a `HirType` alone and answers for every binding of that type,
//! whatever the body does with it.

use std::collections::HashSet;

use axle_hir::{ArraySize, HirType, TypeId};

/// `true` for a local type whose teardown frees a single-owner allocation
/// outright — the shapes `mk_dec_stmt` releases with `DropArray` /
/// `FreeArray` / `DropOwnedObject` / `DropTraitObject` / `StackDtor`.
/// Refcounted, weak and owning-enum locals are excluded: their discipline is
/// balance, not release.
///
/// **Exhaustive.** A variant swept into a `_` answers "not reclaimable", which
/// is a leak of every value the local supersedes and reads at the one call
/// site exactly like a variant somebody decided was not reclaimable. A new
/// `HirType` breaks this match instead.
///
/// `value_dtors` names the value types that carry a teardown — a struct with
/// owning fields. A struct local **is** its storage, so a re-assignment
/// overwrites the fields in place and whatever they held has no name left; the
/// reclaim releases it before the store, and scope exit releases the final
/// value.
///
/// `traits` names the trait ids: a `dyn Trait` local is one heap object
/// released by tag dispatch, which the type alone cannot distinguish from a
/// struct value.
pub(in super::super) fn is_reclaimable_local_ty(
    ty: &HirType,
    value_dtors: &HashSet<TypeId>,
    traits: &HashSet<TypeId>,
) -> bool {
    match ty {
        HirType::Array {
            size: ArraySize::Dynamic,
            ..
        }
        | HirType::HeapOwned(_)
        | HirType::TraitObject { .. } => true,
        HirType::User(tid) => value_dtors.contains(tid) || traits.contains(tid),
        // `T | null` owns what `T` owns whenever it is not null; the release
        // skips a null, so superseding a null releases nothing.
        HirType::Nullable(inner) => is_reclaimable_local_ty(inner, value_dtors, traits),

        // A static array is inline in the frame; `Borrow`, `Ptr`, `ArenaRef`
        // and a `Vec` lane name storage somebody else releases. A `string`
        // has its own ownership question (`returns_owned_string`), and
        // `HeapShared` / `HeapWeak` are balanced rather than released once.
        HirType::Array {
            size: ArraySize::Static(_),
            ..
        }
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::ArenaRef(..)
        | HirType::Vec { .. }
        | HirType::String
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_) => false,

        // Nothing below holds an allocation this local releases outright.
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
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Range(_)
        | HirType::TypeParam(_)
        | HirType::Error => false,
    }
}
