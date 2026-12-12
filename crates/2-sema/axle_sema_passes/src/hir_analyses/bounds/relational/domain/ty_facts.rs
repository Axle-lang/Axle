//! The two type questions the relational engine asks everywhere.
//!
//! Both are pure functions of a [`HirType`], answered here once rather than
//! by a private copy in each consumer (`decompose`, `size_effect`,
//! `interproc_fault`, `fault_lower`). One copy per consumer is one place a
//! width or a wrapper can be forgotten, and the answers gate a *rewrite*: a
//! width that reads `None` silently declines an elision, a class that reads
//! `None` silently drops a container from the size domain.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

/// Bit width of a machine-integer scalar type, `None` for anything else.
///
/// **Width only — it says nothing about which values fit.** `u64` and `i64`
/// both answer 64 and do not hold the same numbers, so a caller asking
/// "is this cast value-preserving" must ask [`axle_common::IntKind::fits_in`]
/// instead; the callers that legitimately want a width are comparing an
/// index's width against a length's, where the domain is already signed.
///
/// One line over `HirType::int_kind`, so a new integer width is answered here
/// the moment it is classified there rather than silently returning `None` —
/// which would make every relation stated across its casts invisible, a loss
/// indistinguishable from a bound that failed to prove.
pub(crate) fn int_bits(ty: &HirType) -> Option<u32> {
    ty.int_kind().map(|k| k.bits())
}

/// The class a container-typed value names, peeling ownership / borrow /
/// nullable / arena / **pointer** wrappers to reach the underlying `User` type.
///
/// Wider than [`HirType::peel_class_id`] by exactly the `ptr<T>` arm: a raw
/// pointer to a container is still a container here, because the relational
/// engine reasons about the object reached, not about how the callee spells the
/// parameter. The wrapper peeling itself is [`HirType::peel_class_id`]'s, so a
/// wrapper added there is answered here at once; only the pointer — and a
/// pointer buried under a wrapper — is peeled on top. Withholding a class only
/// removes a container from the size domain (a kept check), never elides one.
pub(crate) fn class_of(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::Ptr(Some(inner)) => class_of(inner),
        // A wrapper `peel_class_id` already peels: it answers `Some` for
        // everything but a pointer under the wrapper, which is the one case this
        // recursion reaches.
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::HeapWeak(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner)
        | HirType::ArenaRef(inner, _) => ty.peel_class_id().or_else(|| class_of(inner)),
        _ => ty.peel_class_id(),
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::ArenaId;
    use axle_hir_core::ty::ArraySize;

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
            HirType::ArenaRef(Box::new(HirType::User(c)), ArenaId::new(0)),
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
                size: ArraySize::Dynamic,
            }),
            None,
            "an array of a class is not itself a class shape"
        );
    }
}
