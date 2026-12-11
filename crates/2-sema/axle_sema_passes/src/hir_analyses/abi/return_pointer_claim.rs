//! What each function's declaration may claim about the pointer it returns.
//!
//! `nonnull` and `noundef` on a return are claims about the value a `ret` hands
//! back. They hold when the returned type is non-null by construction (the
//! frame's proof standing in for a `Shared<T>`, whose zeroed slot is null) and
//! the function cannot raise: the unwind edge of a raising function returns
//! `undef`, so no claim about its value survives.
//!
//! Entry: `main_signature` stamped every `effective_return_type`, the exception
//! sets are final and `trait_box_synth` has added its shims. Exit: every
//! function carries a [`ReturnPointerClaim`]. An un-run pass leaves every
//! function `Unclaimed`, the declaration every caller can rely on.

use axle_hir_core::verdict::ReturnPointerClaim;

use axle_hir::program::{HirFunction, HirProgram};

/// Stamp every function's [`ReturnPointerClaim`].
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        f.set_return_pointer_claim(verdict(f));
    }
}

/// The claim for one function: both halves must hold.
fn verdict(f: &HirFunction) -> ReturnPointerClaim {
    let proven_non_null = f
        .return_nullability
        .admits_nonnull_attr(&f.effective_return_type);
    match proven_non_null && !f.may_throw() {
        true => ReturnPointerClaim::NonNull,
        false => ReturnPointerClaim::Unclaimed,
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::TypeId;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{ErrorMask, PointerNullability};

    use super::*;

    fn returning(ty: HirType, nullability: PointerNullability) -> HirFunction {
        let mut f = HirFunction {
            effective_return_type: ty,
            ..Default::default()
        };
        f.set_return_nullability(nullability);
        f
    }

    fn owned() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(3))))
    }

    fn shared() -> HirType {
        HirType::HeapShared(Box::new(HirType::User(TypeId::new(3))))
    }

    /// An owned pointer is non-null by construction, whatever the frame proved.
    #[test]
    fn test_verdict_an_owned_pointer_return_is_claimed() {
        let f = returning(owned(), PointerNullability::MaybeNull);
        assert_eq!(verdict(&f), ReturnPointerClaim::NonNull);
    }

    /// A zeroed `Shared<T>` slot hands out null, so the type alone proves
    /// nothing: the frame's proof is what admits the claim.
    #[test]
    fn test_verdict_a_shared_return_needs_the_frames_proof() {
        let unproven = returning(shared(), PointerNullability::MaybeNull);
        assert_eq!(verdict(&unproven), ReturnPointerClaim::Unclaimed);
        let proven = returning(shared(), PointerNullability::NonNull);
        assert_eq!(verdict(&proven), ReturnPointerClaim::NonNull);
    }

    /// The unwind edge of a raising function returns `undef`.
    #[test]
    fn test_verdict_a_raising_function_claims_nothing() {
        let mut f = returning(owned(), PointerNullability::NonNull);
        f.set_escapes(ErrorMask::unnamed());
        assert_eq!(verdict(&f), ReturnPointerClaim::Unclaimed);
    }

    #[test]
    fn test_verdict_a_scalar_return_claims_nothing() {
        let f = returning(HirType::I64, PointerNullability::NonNull);
        assert_eq!(verdict(&f), ReturnPointerClaim::Unclaimed);
    }

    /// An unstamped function declares nothing.
    #[test]
    fn test_verdict_default_function_claims_nothing() {
        assert_eq!(
            verdict(&HirFunction::default()),
            ReturnPointerClaim::Unclaimed
        );
    }
}
