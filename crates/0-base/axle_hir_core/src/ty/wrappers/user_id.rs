//! Which user type a value is, read through its wrappers.
//!
//! Three questions, apart from [`HirType::peel_class_id`]: that one answers a
//! trait object with its trait, which names a contract and not the type of the
//! value behind it. Every match is exhaustive, so a new `HirType` variant has
//! to be placed in each.

use crate::ids::TypeId;
use crate::ty::HirType;

impl HirType {
    /// The user type under the ownership, nullable and arena wrappers: a class,
    /// a struct or an enum named directly. Unlike [`Self::peel_class_id`] a
    /// trait object answers `None`: it names a contract, not the type of the
    /// value behind it.
    pub fn peel_user_id(&self) -> Option<TypeId> {
        match self {
            HirType::User(id) => Some(*id),
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner) => inner.peel_user_id(),
            HirType::ArenaRef(inner, _) => inner.peel_user_id(),
            HirType::TraitObject { .. }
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
            | HirType::Error
            | HirType::String
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::Ptr(_)
            | HirType::TypeParam(_) => None,
        }
    }

    /// The user type a value of this type is, once its `| null` is set aside:
    /// the enum a variant pattern matches against. A value behind an ownership
    /// wrapper answers `None`.
    pub fn nullable_user_id(&self) -> Option<TypeId> {
        match self.peel_nullable() {
            HirType::User(id) => Some(*id),
            HirType::TraitObject { .. }
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Nullable(_)
            | HirType::ArenaRef(_, _)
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
            | HirType::Error
            | HirType::String
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::Ptr(_)
            | HirType::TypeParam(_) => None,
        }
    }

    /// Whether a field receiver of this type is a class object — the object
    /// itself or an owning, shared, borrowed or arena pointer to it. A raw
    /// pointer is not: it carries no claim about the bytes behind it, so a
    /// store through it may address anything.
    pub fn names_class_object(&self) -> bool {
        match self {
            HirType::User(_) | HirType::TraitObject { .. } => true,
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::Borrow(inner)
            | HirType::ArenaRef(inner, _) => matches!(**inner, HirType::User(_)),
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
            | HirType::HeapWeak(_)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }
}
