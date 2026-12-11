//! Pointee-layout parameter attributes (`dereferenceable(N)` + `align`)
//! — lowering only.
//!
//! Complements [`super::nullness`] (which answers `nonnull` / `noundef`): where
//! a pointer param is both `nonnull` and addresses a *sized, live* value, this
//! answers the pointee's layout — `dereferenceable(size_of)`, so the whole
//! pointee is readable and LLVM may hoist / CSE / speculate loads through it,
//! plus `align(align_of)` for aligned accesses and vectorisation, opaque
//! pointers having erased the pointee alignment. Both are projections of one
//! sized-live-pointee fact, read off the kernel's
//! [`crate::ProgramCodegen::abi_layout`] oracle through
//! [`pointee::layout_of`] — the copy the return slot shares. Why only
//! `own` / `shared` / `borrow` / `arenaref` of a class qualify is in the attrs
//! page; the gate here is sema's non-null stamp, projected, never re-derived.
//!
//! The two travel together because both rest on that same sized-live-pointee
//! fact: a pointer whose extent is known but whose alignment is not would still
//! need a second door, and the layout oracle answers both in one query.

use axle_hir::program::HirParameter;

use super::SlotShape;
use crate::optimization::attrs::pointee::{self, PointeeLayout};
use crate::{read, ProgramCodegen};

/// The pointee layout one parameter's slot promises, or `None` when it
/// promises nothing.
///
/// The gate is sema's non-null stamp: `dereferenceable(n)` promises `n` live
/// bytes, and a pointer that may be null has none. The layout itself comes
/// from [`pointee::layout_of`], the one copy shared with the return slot.
pub(crate) fn promised_layout(
    cg: &ProgramCodegen<'_, '_>,
    p: &HirParameter,
    shape: SlotShape,
) -> Option<PointeeLayout> {
    if !read::parameter::abi_attrs(p).nonnull || shape != SlotShape::Pointer {
        return None;
    }
    pointee::layout_of(cg, read::parameter::ty(p))
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;
    use axle_hir_core::ids::TypeId;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::ParamAbiAttrs;

    use axle_hir::program::HirProgram;
    use axle_hir_exports::StdlibMetadata;

    use axle_codegen_llvm_kernel::ir::Context;
    use axle_codegen_llvm_kernel::types::Packing;

    use super::*;
    use crate::{CodegenOptions, ProgramCodegen};

    /// The class the assertions read: `{ i64, i64 }`, so its ABI size and
    /// alignment are values to compare against rather than whatever the
    /// target makes of an empty struct.
    const CLASS_ID: TypeId = TypeId::new(3);
    const CLASS_SIZE_BYTES: u64 = 16;
    const CLASS_ALIGN_BYTES: u64 = 8;

    /// A `ProgramCodegen` with `CLASS_ID` registered as `{ i64, i64 }`.
    fn cg_with_class<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        let mut cg = ProgramCodegen::new_with_opts(
            context,
            "param_deref_test",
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

    /// A parameter sema stamped `nonnull`, of type `ty`.
    fn param(ty: HirType) -> HirParameter {
        HirParameter {
            ty,
            abi_attrs: ParamAbiAttrs {
                nonnull: true,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// An `own<Klass>` slot answers the class's real numbers — an
    /// equality, so a size and an alignment that were swapped or read off
    /// the wrong type fail here rather than reading as "present".
    #[test]
    fn test_layout_of_owned_class_param_is_the_class_size_and_alignment() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = cg_with_class(&context, &hir);
        let p = param(HirType::HeapOwned(Box::new(HirType::User(CLASS_ID))));
        assert_eq!(
            promised_layout(&cg, &p, SlotShape::Pointer),
            Some(PointeeLayout {
                size: CLASS_SIZE_BYTES,
                align: CLASS_ALIGN_BYTES,
            })
        );
    }

    /// Every shape that supplies no evidence answers `None`: a `weak<T>`
    /// payload may already have been freed, an unstamped parameter has no
    /// liveness proof to project, a pointee codegen cannot resolve has no
    /// size, and a non-pointer slot cannot bear the attributes at all.
    #[test]
    fn test_layout_is_absent_without_a_live_sized_nonnull_pointee() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = cg_with_class(&context, &hir);
        let owned = HirType::HeapOwned(Box::new(HirType::User(CLASS_ID)));

        let unstamped = HirParameter {
            ty: owned.clone(),
            ..Default::default()
        };
        for (what, p, shape) in [
            (
                "a weak payload may already be freed",
                param(HirType::HeapWeak(Box::new(HirType::User(CLASS_ID)))),
                SlotShape::Pointer,
            ),
            (
                "no nonnull stamp is no evidence",
                unstamped,
                SlotShape::Pointer,
            ),
            (
                "an unresolved pointee has no size",
                param(HirType::HeapOwned(Box::new(HirType::User(TypeId::new(99))))),
                SlotShape::Pointer,
            ),
            (
                "a non-pointer slot cannot bear the attributes",
                param(owned),
                SlotShape::Other,
            ),
        ] {
            assert_eq!(promised_layout(&cg, &p, shape), None, "{what}");
        }
    }
}
