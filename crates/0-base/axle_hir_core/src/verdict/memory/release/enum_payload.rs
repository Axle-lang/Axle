//! What the payload of an enum owes at its release: one
//! [`ReleaseShape`] per payload field type, and the two questions read off it.
//!
//! Entry invariant: a fully-resolved type. Exit invariant: one exhaustive match,
//! [`HirType::enum_payload_release`], so a new variant must be classified before
//! the crate compiles.

use crate::ty::{ArraySize, HirType};
use crate::verdict::{ArrayElementCleanup, ReleaseShape};

impl HirType {
    /// `true` for a payload field type whose value the enum must release when it
    /// dies: the declaration gate, the collector of owning enums and the
    /// teardown itself ask the same match, so none can leave out a field another
    /// releases.
    pub fn enum_payload_owns_resource(&self) -> bool {
        self.enum_payload_release(|_| ArrayElementCleanup::None)
            .is_some()
    }

    /// `true` when an enum built from an operand of this type becomes the owner of
    /// what the operand held, so the operand must have been its owner to give.
    ///
    /// A `Shared<T>` operand is not: the constructor takes a reference of its own,
    /// which the enum's release gives back.
    pub fn enum_payload_is_taken_over(&self) -> bool {
        !matches!(
            self.enum_payload_release(|_| ArrayElementCleanup::None),
            None | Some(ReleaseShape::Shared(_))
        )
    }

    /// The release a payload field of this type is owed when its enum dies, `None`
    /// for one that owns nothing.
    ///
    /// `slots_of` answers for the element type of a `T[]`: what its slots are owed
    /// is the type table's to say, and a caller asking only *whether* the payload
    /// owns something answers with [`ArrayElementCleanup::None`].
    ///
    /// Enumerated with no wildcard, so a new pointer type is classified here
    /// before it can slip into a payload.
    pub fn enum_payload_release(
        &self,
        slots_of: impl FnOnce(&HirType) -> ArrayElementCleanup,
    ) -> Option<ReleaseShape> {
        match self {
            HirType::String => Some(ReleaseShape::String),

            // A boxed value that is not a class is not a payload the language
            // lets be written, so only a class pointee is owned.
            HirType::HeapOwned(_) => self
                .directly_owned_user()
                .map(|class| ReleaseShape::Object(Some(class))),

            HirType::HeapShared(pointee) => Some(ReleaseShape::Shared(pointee.peel_class_id())),
            HirType::HeapWeak(_) => Some(ReleaseShape::Weak),

            // A `T[N]` is laid out in the payload and has no buffer to free.
            HirType::Array { size, elem } => match size {
                ArraySize::Dynamic => Some(ReleaseShape::Array(slots_of(elem))),
                ArraySize::Static(_) => None,
            },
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
            | HirType::ArenaRef(..)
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
}

#[cfg(test)]
mod tests {
    use crate::ids::TypeId;

    use super::*;

    /// The shape is pinned and not only "owns something": a wrong one is a leak, a
    /// double free, or a `drop()` that never runs.
    #[test]
    fn test_enum_payload_release_names_one_shape_for_each_owning_type() {
        let class = TypeId::new(3);
        let release = |ty: &HirType| ty.enum_payload_release(|_| ArrayElementCleanup::FreeBuffer);
        assert_eq!(release(&HirType::String), Some(ReleaseShape::String));
        assert_eq!(
            release(&HirType::HeapOwned(Box::new(HirType::User(class)))),
            Some(ReleaseShape::Object(Some(class))),
            "the class travels with the shape so the emit site resolves the dtor without re-peeling"
        );
        assert_eq!(
            release(&HirType::HeapShared(Box::new(HirType::User(class)))),
            Some(ReleaseShape::Shared(Some(class)))
        );
        assert_eq!(
            release(&HirType::HeapWeak(Box::new(HirType::User(class)))),
            Some(ReleaseShape::Weak),
            "a weak payload releases the weak count only — never a strong dtor/free"
        );
        assert_eq!(
            release(&HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            }),
            Some(ReleaseShape::Array(ArrayElementCleanup::FreeBuffer)),
            "what the slots are owed is the caller's answer, carried as given"
        );
        // A boxed non-class `HeapOwned` is not a representable object payload:
        // it must classify as owning *nothing*, not as an `Object` with no class.
        assert_eq!(release(&HirType::HeapOwned(Box::new(HirType::I32))), None);
        assert_eq!(
            release(&HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Static(4),
            }),
            None,
            "a static T[N] is inline — no allocation to release"
        );
    }
}

#[cfg(test)]
#[path = "enum_payload_tests.rs"]
mod enum_payload_tests;
