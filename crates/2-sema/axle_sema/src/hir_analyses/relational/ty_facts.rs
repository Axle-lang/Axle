//! The two type questions the relational engine asks everywhere.
//!
//! Both are pure functions of a [`HirType`], and both were previously answered
//! by a private copy in each consumer (`decompose`, `size_effect`,
//! `interproc_fault`, `fault_lower`). One copy per consumer is one place a
//! width or a wrapper can be forgotten, and the answers gate a *rewrite*: a
//! width that reads `None` silently declines an elision, a class that reads
//! `None` silently drops a container from the size domain.

use axle_hir::{HirType, TypeId};

/// Bit width of a signed integer scalar type, `None` for anything else.
///
/// Every integer type in Axle is signed, so the width alone decides whether a
/// cast is value-preserving (`outer >= inner`) and whether an index can be
/// carried into a length's type without truncating.
///
/// Enumerated (no `_`): a future integer width answered `None` here would make
/// every relation stated across its casts invisible — a silent loss of every
/// bound proved through it, indistinguishable from a bound that failed to prove.
pub(super) fn int_bits(ty: &HirType) -> Option<u32> {
    match ty {
        HirType::I8 => Some(8),
        HirType::I16 => Some(16),
        HirType::I32 => Some(32),
        HirType::I64 => Some(64),
        HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Nullable(_)
        | HirType::ArenaRef(..)
        | HirType::Ptr(_)
        | HirType::TypeParam(_)
        | HirType::Error => None,
    }
}

/// The class a container-typed value names, peeling ownership / borrow /
/// nullable / arena / **pointer** wrappers to reach the underlying `User` type.
///
/// Wider than [`HirType::peel_class_id`] by exactly the `ptr<T>` arm: a raw
/// pointer to a container is still a container here, because the relational
/// engine reasons about the object reached, not about how the callee spells the
/// parameter. Withholding a class only removes a container from the size domain
/// (a kept check), never elides one.
pub(super) fn class_of(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::User(id) => Some(*id),
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::HeapWeak(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner) => class_of(inner),
        HirType::ArenaRef(inner, _) => class_of(inner),
        HirType::Ptr(Some(inner)) => class_of(inner),
        HirType::Ptr(None)
        | HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::TypeParam(_)
        | HirType::Error => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_int_bits_signed_integers_report_their_width() {
        assert_eq!(int_bits(&HirType::I8), Some(8));
        assert_eq!(int_bits(&HirType::I16), Some(16));
        assert_eq!(int_bits(&HirType::I32), Some(32));
        assert_eq!(int_bits(&HirType::I64), Some(64));
    }

    #[test]
    fn test_int_bits_non_integer_is_none() {
        assert_eq!(int_bits(&HirType::F64), None);
        assert_eq!(int_bits(&HirType::Bool), None);
        assert_eq!(int_bits(&HirType::User(TypeId::new(1))), None);
    }

    #[test]
    fn test_class_of_peels_every_wrapper_to_the_class() {
        let c = TypeId::new(4);
        for ty in [
            HirType::User(c),
            HirType::HeapOwned(Box::new(HirType::User(c))),
            HirType::HeapShared(Box::new(HirType::User(c))),
            HirType::HeapWeak(Box::new(HirType::User(c))),
            HirType::Borrow(Box::new(HirType::User(c))),
            HirType::Nullable(Box::new(HirType::User(c))),
            HirType::ArenaRef(Box::new(HirType::User(c)), axle_hir::ArenaId::new(0)),
            // The arm `HirType::peel_class_id` does not have.
            HirType::Ptr(Some(Box::new(HirType::User(c)))),
        ] {
            assert_eq!(class_of(&ty), Some(c), "{:?} must peel to the class", ty);
        }
    }

    #[test]
    fn test_class_of_non_class_shape_is_none() {
        assert_eq!(class_of(&HirType::I64), None);
        assert_eq!(class_of(&HirType::Ptr(None)), None);
        assert_eq!(
            class_of(&HirType::Array {
                elem: Box::new(HirType::User(TypeId::new(4))),
                size: axle_hir::ArraySize::Dynamic,
            }),
            None,
            "an array of a class is not itself a class shape"
        );
    }
}
