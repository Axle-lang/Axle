//! Pointee-layout parameter attributes (`dereferenceable(N)` + `align`)
//! — lowering only.
//!
//! Complements [`super::nullness`] (which answers `nonnull` / `noundef`):
//! where a pointer param is both `nonnull` and addresses a *sized, live*
//! value, this answers the pointee's layout — `dereferenceable(size_of)`,
//! so the whole pointee is readable and LLVM may hoist / CSE / speculate
//! loads through it, plus `align(align_of)` for aligned accesses and
//! vectorisation, opaque pointers having erased the pointee alignment.
//! Both are projections of one sized-live-pointee fact, read off the
//! kernel's [`crate::hir_codegen::ProgramCodegen::abi_layout`] oracle
//! through [`super::super::pointee::layout_of`] — the copy the return
//! slot shares — with no extra sema.
//!
//! ## Soundness — why only own / shared / borrow / arenaref of a class
//!
//! `dereferenceable(N)` is a promise that `N` bytes at the pointer are
//! always safe to read; an over-stated `N` is UB on a speculative load.
//! It is stamped only for the pointer wrappers whose pointee is a
//! resolvable user class of statically-known size AND whose payload is
//! guaranteed live for the callee's duration:
//!
//!   - `own<T>`      — the callee owns a heap `T` (`malloc(size_of T)`).
//!   - `shared<T>`   — the caller holds a strong ref, so the payload is
//!                     live; the pointer addresses the `size_of(T)`
//!                     payload (the copy in `alloc::transitions` writes
//!                     exactly that many bytes at it).
//!   - `borrow<T>`   — an immutable borrow of a live `T`.
//!   - `arenaref<T>` — an arena-allocated live `T`.
//!
//! Which of those a type is, and what it measures, is
//! [`pointee::layout_of`]'s answer — shared with the return slot so the two
//! positions cannot disagree. What this module decides is the *gate*: sema's
//! non-null stamp, projected, never re-derived (CONV-001).

use axle_hir::HirParameter;

use crate::hir_codegen::optimization::attrs::pointee::{self, PointeeLayout};
use crate::hir_codegen::ProgramCodegen;

use super::SlotShape;

/// Stamp `dereferenceable(size_of(pointee))` on each parameter that is a
/// non-null owning/borrowing pointer to a sized, live user class.
/// No-op for every other parameter (and when the LLVM build lacks the
/// attribute kind id).
/// The pointee layout one parameter's slot may advertise, or `None` when it
/// advertises nothing.
///
/// The gate is sema's non-null stamp: `dereferenceable(n)` promises `n` live
/// bytes, and a pointer that may be null has none. The layout itself comes
/// from [`pointee::layout_of`], the one copy shared with the return slot.
pub(in crate::hir_codegen) fn layout(
    cg: &ProgramCodegen<'_, '_>,
    p: &HirParameter,
    shape: SlotShape,
) -> Option<PointeeLayout> {
    if !p.abi_attrs.nonnull || shape != SlotShape::Pointer {
        return None;
    }
    pointee::layout_of(cg, &p.ty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::{HirProgram, HirType, ParamAbiAttrs, TypeId};
    use inkwell::context::Context;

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
        let i64_ty = context.i64_type();
        let st = context.opaque_struct_type("T.Klass");
        st.set_body(&[i64_ty.into(), i64_ty.into()], false);
        cg.mcg.type_mapper.register_user_type(CLASS_ID.0, st);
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
        let context = Context::create();
        let hir = HirProgram::default();
        let cg = cg_with_class(&context, &hir);
        let p = param(HirType::HeapOwned(Box::new(HirType::User(CLASS_ID))));
        assert_eq!(
            layout(&cg, &p, SlotShape::Pointer),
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
        let context = Context::create();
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
            assert_eq!(layout(&cg, &p, shape), None, "{what}");
        }
    }
}
