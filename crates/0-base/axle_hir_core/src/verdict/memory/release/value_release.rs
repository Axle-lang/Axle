//! How a value nobody consumes is released: a task's result no `await` takes, a
//! machine's result a cancel discards, a child a join will not hand on.
//!
//! No statement of a body releases such a value, so the release travels with the
//! launch, the machine or the join, and the runtime runs it.

use crate::ids::TypeId;
use crate::ty::{ArraySize, HirType};
use crate::verdict::{ArrayElementCleanup, ArrayRelease, ElementOwnership, SlotDropKind};

/// The release one unconsumed value is owed.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ValueRelease {
    /// The runtime has a primitive for it.
    Slot(SlotDropKind),
    /// A dynamic `T[]`: the runtime calls the function codegen emits for its
    /// shape. Boxed, because an expression holds its launch inline and every
    /// expression would pay for the array's type.
    Array(Box<UnconsumedArray>),
}

/// An array nobody consumes, and what releasing it takes.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UnconsumedArray {
    /// The `T[]` type of the value. A reader that holds the expression reads its
    /// type there; the others size the buffer's free by this one.
    pub array: HirType,
    /// What each live slot is owed before the buffer goes.
    pub element_cleanup: ArrayElementCleanup,
}

impl UnconsumedArray {
    /// The release of the array and of what its slots own.
    pub fn release(&self) -> ArrayRelease {
        ArrayRelease::Walked {
            array: self.array.clone(),
            element_cleanup: self.element_cleanup.clone(),
        }
    }
}

impl ValueRelease {
    /// The release of a `T[]`, nullable or not, whose buffer is owned and whose
    /// slots nothing proves to be its own; `None` for any other type.
    ///
    /// A counted slot is still released, its count being its own. An object or
    /// a string in a slot is left alone, which leaks it.
    pub fn of_array_with_unproven_slots(
        ty: &HirType,
        has_dtor: impl Fn(TypeId) -> bool,
    ) -> Option<Self> {
        let array = ty.peel_nullable();
        let HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } = array
        else {
            return None;
        };
        let element_cleanup =
            ArrayElementCleanup::classify(elem, has_dtor, ElementOwnership::borrowed());
        Some(Self::Array(Box::new(UnconsumedArray {
            array: array.clone(),
            element_cleanup,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verdict::RefcountAtomicity;

    const CLASS: TypeId = TypeId::new(3);

    fn array_of(elem: HirType, size: ArraySize) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size,
        }
    }

    fn cleanup_of(ty: &HirType) -> Option<ArrayElementCleanup> {
        match ValueRelease::of_array_with_unproven_slots(ty, |class| class == CLASS)? {
            ValueRelease::Array(owed) => Some(owed.element_cleanup),
            ValueRelease::Slot(_) => None,
        }
    }

    #[test]
    fn test_of_array_with_unproven_slots_releases_a_count_and_no_object() {
        let class = || Box::new(HirType::User(CLASS));
        let cases = [
            (HirType::I32, ArrayElementCleanup::None),
            (HirType::String, ArrayElementCleanup::None),
            (HirType::HeapOwned(class()), ArrayElementCleanup::None),
            (
                HirType::HeapShared(class()),
                ArrayElementCleanup::RefcountDec(Some(CLASS), RefcountAtomicity::Atomic),
            ),
        ];
        for (elem, cleanup) in cases {
            let array = array_of(elem, ArraySize::Dynamic);
            assert_eq!(cleanup_of(&array), Some(cleanup.clone()), "{array:?}");
            let nullable = HirType::Nullable(Box::new(array));
            assert_eq!(cleanup_of(&nullable), Some(cleanup), "{nullable:?}");
        }
    }

    #[test]
    fn test_of_array_with_unproven_slots_refuses_what_is_no_heap_buffer() {
        let types = [
            HirType::I32,
            HirType::String,
            array_of(HirType::I32, ArraySize::Static(4)),
        ];
        for ty in types {
            assert_eq!(cleanup_of(&ty), None, "{ty:?}");
        }
    }
}
