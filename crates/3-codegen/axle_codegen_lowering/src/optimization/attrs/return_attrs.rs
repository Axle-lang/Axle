//! The return-position attribute plan: `nonnull`, `noundef`, `noalias` and
//! `dereferenceable`, as comparable data attached to a declaration.
//!
//! Every one projects a fact sema stamped, and codegen derives no nullness or
//! aliasing fact of its own:
//!
//! - `nonnull` — from `return_pointer_claim`, which sema concluded from the
//!   frame's nullness proof read against the effective return type and from the
//!   function's exception set.
//! - `noundef` — that fact's companion: the value must be well-defined rather
//!   than `undef`, so LLVM may assume it and not poison-widen a use.
//! - `noalias` — from `returned_storage`: the callee returns a block nothing
//!   else can reach, so a caller may cache loads across the call.
//! - `dereferenceable(N)` — the pointee is a sized, live value, stated at the
//!   return slot the same way the parameter door states it.
//! - `range(iN lo, hi)` — from `result_window`, which sema stamped on a bounded
//!   integer result whose every return was held to the window; the linkage gate
//!   is the lowering's own ([`value_window`]).
//!
//! A function whose unwind edge returns `undef` is never claimed: `nonnull` and
//! `noundef` are claims about the returned *value*, and a throwing function has
//! a path that returns none. `noalias` is exempt, since an `undef` return
//! aliases nothing. Why each is sound is in the attrs page.
//!
//! The plan is assembled as data, then attached by the annotate door
//! (`apply_fn_plan`), so a derivation is testable by equality with no LLVM
//! context in reach and an operand LLVM would reject is screened before anything
//! is attached. The pointee size / alignment `dereferenceable` needs comes from
//! the kernel's layout oracle, never a re-derived `size_of`.

use axle_hir_core::ty::HirType;

use axle_hir::program::HirFunction;

use axle_codegen_llvm_kernel::annotate::{AttrKind, ProvenAlignment, ReturnAttrPlan};

use crate::optimization::attrs::pointee;
use crate::optimization::attrs::value_window::{self, WindowClaim};
use crate::{read, ProgramCodegen};

/// The whole return-position plan.
///
/// A withheld `return_pointer_claim` disqualifies every claim about the
/// returned *value* (see the attrs page) — `noalias` excepted, since an
/// `undef` return aliases nothing, so it is gated on the freshness proof
/// alone.
pub(crate) fn plan(
    cg: &ProgramCodegen<'_, '_>,
    effective_return: &HirType,
    f: &HirFunction,
) -> ReturnAttrPlan {
    let mut attrs = Vec::new();
    let nonnull = read::function::return_claims_nonnull(f);
    if nonnull {
        attrs.push(AttrKind::Nonnull);
        attrs.push(AttrKind::Noundef);
    }
    if read::function::returns_fresh_object(f) {
        attrs.push(AttrKind::Noalias);
    }
    // One layout drives both claims, so a class cannot be one size as an
    // argument and another as a result.
    let (dereferenceable, align) = match nonnull
        .then(|| pointee::layout_of(cg, effective_return))
        .flatten()
    {
        Some(layout) => (
            Some(layout.size),
            ProvenAlignment::from_abi_alignment(layout.align),
        ),
        None => (None, None),
    };
    ReturnAttrPlan {
        attrs,
        dereferenceable,
        align,
        range: value_window::result_range(read::function::result_window(f), WindowClaim::of(cg, f)),
    }
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;
    use axle_hir_core::ids::TypeId;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::verdict::{ReturnPointerClaim, ReturnedStorage};

    use axle_hir::program::HirProgram;
    use axle_hir_exports::StdlibMetadata;

    use axle_codegen_llvm_kernel::ir::Context;
    use axle_codegen_llvm_kernel::types::Packing;

    use super::*;
    use crate::{CodegenOptions, ProgramCodegen};

    /// The class the assertions read: `{ i64, i64 }`, so its ABI size is a
    /// value to compare against rather than whatever the target makes of an
    /// empty struct.
    const CLASS_ID: TypeId = TypeId::new(3);
    const CLASS_SIZE_BYTES: u64 = 16;
    /// Two `i64` fields: the ABI alignment the plan states.
    const CLASS_ALIGN_BYTES: u32 = 8;

    fn cg_with_class<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        let mut cg = ProgramCodegen::new_with_opts(
            context,
            "ret_attrs_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed");
        let i64_ty = context.types().int(IntBits::B64);
        let st = context.types().named_struct("T.Klass");
        st.set_body(&[i64_ty.into(), i64_ty.into()], Packing::Padded);
        cg.mcg.type_mapper.register_user_type(CLASS_ID, st);
        cg
    }

    fn owned() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(CLASS_ID)))
    }

    /// A function with no fact stamped but the two the plan reads.
    fn stamped(storage: ReturnedStorage, claim: ReturnPointerClaim) -> HirFunction {
        let mut f = HirFunction {
            return_type: owned(),
            returned_storage: Stamped::conservative(storage),
            ..Default::default()
        };
        f.set_return_pointer_claim(claim);
        f
    }

    /// A non-null pointer return earns the nullness pair and the pointee's
    /// real size — and `noalias` on top when sema proved the body returns a
    /// fresh allocation. A move-through return (`SoleOwner`) may alias the caller's own
    /// storage, so it must not.
    #[test]
    fn test_plan_of_a_nonnull_pointer_return_states_nullness_and_size() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = cg_with_class(&context, &hir);
        assert_eq!(
            plan(
                &cg,
                &owned(),
                &stamped(ReturnedStorage::SoleOwner, ReturnPointerClaim::NonNull)
            ),
            ReturnAttrPlan {
                attrs: vec![AttrKind::Nonnull, AttrKind::Noundef],
                dereferenceable: Some(CLASS_SIZE_BYTES),
                align: Some(ProvenAlignment::claim(CLASS_ALIGN_BYTES).expect("a power of two")),
                ..Default::default()
            }
        );
        assert_eq!(
            plan(
                &cg,
                &owned(),
                &stamped(ReturnedStorage::FreshAlloc, ReturnPointerClaim::NonNull)
            ),
            ReturnAttrPlan {
                attrs: vec![AttrKind::Nonnull, AttrKind::Noundef, AttrKind::Noalias],
                dereferenceable: Some(CLASS_SIZE_BYTES),
                align: Some(ProvenAlignment::claim(CLASS_ALIGN_BYTES).expect("a power of two")),
                ..Default::default()
            }
        );
    }

    /// The plan states what sema claimed and nothing the type alone suggests: a
    /// raising function returns `undef` on its unwind edge, so sema withholds
    /// the claim, and every statement about the *value* — the nullness pair
    /// and a byte count — goes with it. `noalias` survives: an `undef` return
    /// aliases nothing.
    #[test]
    fn test_plan_of_an_unclaimed_return_keeps_only_noalias() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = cg_with_class(&context, &hir);
        assert_eq!(
            plan(
                &cg,
                &owned(),
                &stamped(ReturnedStorage::FreshAlloc, ReturnPointerClaim::Unclaimed)
            ),
            ReturnAttrPlan {
                attrs: vec![AttrKind::Noalias],
                ..Default::default()
            }
        );
        assert_eq!(
            plan(
                &cg,
                &owned(),
                &stamped(ReturnedStorage::SoleOwner, ReturnPointerClaim::Unclaimed)
            ),
            ReturnAttrPlan::default()
        );
    }

    /// A claimed return whose pointee codegen cannot resolve has no size to
    /// promise: the nullness pair stands, the byte count does not.
    #[test]
    fn test_plan_states_no_size_for_a_pointee_it_cannot_resolve() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = cg_with_class(&context, &hir);
        let unknown = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(99))));
        let planned = plan(
            &cg,
            &unknown,
            &stamped(ReturnedStorage::SoleOwner, ReturnPointerClaim::NonNull),
        );
        assert_eq!(planned.attrs, vec![AttrKind::Nonnull, AttrKind::Noundef]);
        assert_eq!(planned.dereferenceable, None);
    }
}
