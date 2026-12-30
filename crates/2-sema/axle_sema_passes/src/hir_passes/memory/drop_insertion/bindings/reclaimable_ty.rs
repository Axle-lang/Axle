//! Which local types a reclaim releases outright — the type half of
//! `local_reclaim`'s eligibility.
//!
//! Split from the flow half because it is a different question: this one is
//! asked of a `HirType` alone and answers for every binding of that type,
//! whatever the body does with it.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{ArraySize, HirType};

/// The type tables the reclaim reads to say whether a local's type is one it
/// releases outright.
#[derive(Clone, Copy)]
pub(in super::super) struct ReclaimableTypes<'a> {
    /// The value types that carry a teardown — a struct with owning fields. A
    /// struct local **is** its storage, so a re-assignment overwrites the fields
    /// and whatever they held has no name left; the reclaim releases it before
    /// the store, and scope exit releases the final value.
    pub(in super::super) value_destructors: &'a HashSet<TypeId>,
    /// The trait ids: a `Trait` local is one heap object released by tag
    /// dispatch, which the type alone cannot distinguish from a struct value.
    pub(in super::super) traits: &'a HashSet<TypeId>,
    /// The enums with an owning payload ([`axle_hir_core::ty::HirType::enum_payload_owns_resource`]).
    /// An enum local is an inline value, so a re-assignment overwrites the
    /// payload pointer in place and the displaced payload loses its last name
    /// at that store, exactly like a struct's fields.
    pub(in super::super) owning_enums: &'a HashSet<TypeId>,
}

impl ReclaimableTypes<'_> {
    /// `true` for a local type whose teardown frees a single-owner allocation
    /// outright — the shapes `mk_dec_stmt` releases with `DropArray` /
    /// `FreeArray` / `DropOwnedObject` / `DropTraitObject` / `StackDtor` /
    /// `DropEnumPayload`. Refcounted and weak locals are excluded: their
    /// discipline is balance, not release.
    ///
    /// **Exhaustive.** A variant swept into a `_` answers "not reclaimable",
    /// which is a leak of every value the local supersedes and reads at the one
    /// call site exactly like a variant somebody decided was not reclaimable. A
    /// new `HirType` breaks this match instead.
    pub(in super::super) fn admits(&self, ty: &HirType) -> bool {
        match ty {
            HirType::Array {
                size: ArraySize::Dynamic,
                ..
            }
            | HirType::HeapOwned(_)
            | HirType::TraitObject { .. } => true,
            HirType::User(tid) => {
                self.value_destructors.contains(tid)
                    || self.traits.contains(tid)
                    || self.owning_enums.contains(tid)
            }
            // `T | null` owns what `T` owns whenever it is not null; the release
            // skips a null, so superseding a null releases nothing. An enum is an
            // inline value with no null to skip, and its payload release is keyed
            // on the bare enum type, so a nullable one is not admitted.
            HirType::Nullable(inner) => {
                !matches!(inner.as_ref(), HirType::User(tid) if self.owning_enums.contains(tid))
                    && self.admits(inner)
            }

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
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }

    /// `true` for a type of [`Self::admits`] whose binding is one pointer, so it
    /// can hold a null that a release skips. A struct or an enum is its own
    /// storage: it has no null to start at.
    pub(in super::super) fn admits_null(&self, ty: &HirType) -> bool {
        self.admits(ty) && !self.is_inline_value(ty.peel_nullable())
    }

    /// `true` for a struct or an enum, whose binding is the value itself.
    pub(in super::super) fn is_inline_value(&self, ty: &HirType) -> bool {
        matches!(ty, HirType::User(id) if !self.traits.contains(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNING_ENUM: TypeId = TypeId::new(1);
    const PLAIN_ENUM: TypeId = TypeId::new(2);

    fn admits(ty: &HirType) -> bool {
        let owning_enums = HashSet::from([OWNING_ENUM]);
        ReclaimableTypes {
            value_destructors: &HashSet::new(),
            traits: &HashSet::new(),
            owning_enums: &owning_enums,
        }
        .admits(ty)
    }

    #[test]
    fn test_admits_an_enum_with_an_owning_payload() {
        assert!(admits(&HirType::User(OWNING_ENUM)));
    }

    #[test]
    fn test_admits_refuses_an_enum_without_an_owning_payload() {
        assert!(!admits(&HirType::User(PLAIN_ENUM)));
    }

    #[test]
    fn test_admits_refuses_a_nullable_owning_enum() {
        assert!(!admits(&HirType::Nullable(Box::new(HirType::User(
            OWNING_ENUM
        )))));
    }
}
