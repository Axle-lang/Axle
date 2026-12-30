//! What a value of a type can address: nothing, a buffer, or an object.
//!
//! Entry: any [`HirType`], and an answer for the types a definition declares, which
//! nothing here can open. Exit: a verdict for every type, the widest one for whatever
//! the walk cannot see through.

use crate::ids::TypeId;
use crate::ty::{ArraySize, HirType};

/// The widest thing a value can address. Declared narrowest first, so an aggregate
/// reaches the `max` of its parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[must_use]
pub enum Addressed {
    /// Nothing: the value is its numbers.
    Nothing,
    /// A buffer of its own kind, a `string`'s or an array's, and no object.
    Buffer,
    /// An object, or something the walk could not see through.
    Object,
}

impl Addressed {
    /// What an aggregate laid out by value reaches.
    pub fn of_parts(parts: impl IntoIterator<Item = Self>) -> Self {
        parts.into_iter().max().unwrap_or(Self::Nothing)
    }
}

impl HirType {
    /// The widest thing a value of this type can address. `declared` answers for a
    /// type the program declares; an unknown one is [`Addressed::Object`].
    ///
    /// A value laid out in place answers for its parts: a tuple, a range, a `T[N]`, a
    /// vector. A `T[]` addresses its own block, or what its elements do.
    pub fn addressed(&self, declared: &mut dyn FnMut(TypeId) -> Addressed) -> Addressed {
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
            | HirType::Bounded { .. } => Addressed::Nothing,
            HirType::String => Addressed::Buffer,
            HirType::Array {
                elem,
                size: ArraySize::Dynamic,
            } => elem.addressed(declared).max(Addressed::Buffer),
            HirType::Nullable(inner)
            | HirType::Range(inner)
            | HirType::Array {
                elem: inner,
                size: ArraySize::Static(_),
            }
            | HirType::Vec { elem: inner, .. } => inner.addressed(declared),
            HirType::Tuple(shape) => {
                Addressed::of_parts(shape.iter().map(|elem| elem.addressed(declared)))
            }
            HirType::User(id) => declared(*id),
            HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::TraitObject { .. }
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::TypeParam(_)
            | HirType::Error => Addressed::Object,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ty::TupleShape;

    use super::*;

    const PLAIN: TypeId = TypeId::new(1);
    const CLASS: TypeId = TypeId::new(2);

    fn addressed(ty: &HirType) -> Addressed {
        ty.addressed(&mut |id| match id == PLAIN {
            true => Addressed::Nothing,
            false => Addressed::Object,
        })
    }

    fn fixed(elem: HirType) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size: ArraySize::Static(2),
        }
    }

    fn pair(first: HirType, second: HirType) -> HirType {
        HirType::Tuple(TupleShape::unlabelled(vec![first, second]))
    }

    /// Every shape laid out in place is its parts, at any depth.
    #[test]
    fn test_addressed_inline_numbers_address_nothing() {
        let types = [
            pair(HirType::I32, HirType::User(PLAIN)),
            fixed(HirType::User(PLAIN)),
            fixed(pair(HirType::I32, HirType::F64)),
            HirType::Range(Box::new(HirType::I64)),
            HirType::Nullable(Box::new(fixed(HirType::Bool))),
        ];
        for ty in types {
            assert_eq!(addressed(&ty), Addressed::Nothing, "{ty:?}");
        }
    }

    /// One part is enough to widen the whole.
    #[test]
    fn test_addressed_aggregate_reaches_its_widest_part() {
        let text = pair(HirType::I32, HirType::String);
        let object = pair(HirType::String, HirType::User(CLASS));
        assert_eq!(addressed(&text), Addressed::Buffer);
        assert_eq!(addressed(&object), Addressed::Object);
        assert_eq!(addressed(&fixed(text)), Addressed::Buffer);
        assert_eq!(addressed(&fixed(object)), Addressed::Object);
    }

    /// A growable array has a block of its own, whatever it holds.
    #[test]
    fn test_addressed_dynamic_array_is_at_least_a_buffer() {
        let of = |elem: HirType| HirType::Array {
            elem: Box::new(elem),
            size: ArraySize::Dynamic,
        };
        assert_eq!(addressed(&of(HirType::I32)), Addressed::Buffer);
        assert_eq!(addressed(&of(HirType::User(CLASS))), Addressed::Object);
    }
}
