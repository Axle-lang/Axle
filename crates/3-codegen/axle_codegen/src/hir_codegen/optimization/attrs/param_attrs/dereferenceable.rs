//! Pointee-layout parameter attributes (`dereferenceable(N)` + `align`)
//! — lowering only.
//!
//! Complements [`super::nullness`] (which stamps `nonnull` / `noundef`):
//! where a pointer param is both `nonnull` and addresses a *sized, live*
//! value, this applier reads the pointee's layout off the kernel
//! [`crate::hir_codegen::ProgramCodegen::abi_layout`] oracle and stamps
//! `dereferenceable(size_of(pointee))` (the whole pointee is readable, so
//! LLVM may hoist / CSE / speculate loads through it — LICM) plus
//! `align(align_of(pointee))` (aligned loads/stores + vectorisation,
//! since opaque pointers erased the pointee alignment). Both are pure
//! projections of the same sized-live-pointee fact — no extra sema.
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
//! `weak<T>` is deliberately excluded: a weak pointer's payload may have
//! been freed (the strong count hit zero), so its bytes are NOT
//! guaranteed dereferenceable. Primitive / `String` / array / tuple
//! pointees carry no resolvable class layout here and are skipped
//! (`peel_class_id` → `None`). The nullness/liveness decision is sema's;
//! this site only projects it (CONV-001).

use crate::hir_codegen::ProgramCodegen;
use crate::CodegenError;
use axle_codegen_kernel::{apply_param_align, apply_param_dereferenceable};
use axle_hir::{HirParameter, HirType};
use inkwell::types::BasicTypeEnum;
use inkwell::values::FunctionValue;

/// Stamp `dereferenceable(size_of(pointee))` on each parameter that is a
/// non-null owning/borrowing pointer to a sized, live user class.
/// No-op for every other parameter (and when the LLVM build lacks the
/// attribute kind id).
pub(in crate::hir_codegen) fn apply<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    llvm_fn: FunctionValue<'ctx>,
    params: &[HirParameter],
) -> Result<(), CodegenError> {
    let layout = cg.abi_layout();
    for (i, p) in params.iter().enumerate() {
        if !p.abi_attrs.nonnull {
            continue;
        }
        let Some(param_value) = llvm_fn.get_nth_param(i as u32) else {
            continue;
        };
        if !matches!(param_value.get_type(), BasicTypeEnum::PointerType(_)) {
            continue;
        }
        // Only wrappers with a live, sized pointee — `weak` excluded (its
        // payload may already be freed), everything non-class skipped.
        let class_id = match &p.ty {
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _) => p.ty.peel_class_id(),
            _ => None,
        };
        let Some(class_id) = class_id else {
            continue;
        };
        let Ok(st) = cg.resolve_struct_type(class_id) else {
            continue;
        };
        let n = layout.abi_size(&st);
        if n > 0 {
            apply_param_dereferenceable(cg.context, llvm_fn, n, i as u32);
        }
        // `align align_of(pointee)` on the same slot — under opaque
        // pointers LLVM has erased the pointee type, so without this it
        // assumes the worst alignment and scalarises. The allocators
        // return storage aligned to at least the type's ABI alignment, so
        // it is a sound lower bound. `> 1` only: 0/1 is the trivial ABI
        // default LLVM already assumes.
        let align = u64::from(layout.abi_alignment(&st));
        if align > 1 {
            apply_param_align(cg.context, llvm_fn, align, i as u32)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::{HirProgram, ParamAbiAttrs, TypeId};
    use inkwell::context::Context;
    use inkwell::AddressSpace;

    /// The class the assertions read: `{ i64, i64 }`, so its ABI size
    /// (16) and alignment (8) are values a substring search can pin
    /// rather than whatever the target makes of an empty struct.
    const CLASS_ID: TypeId = TypeId::new(3);
    const CLASS_SIZE_BYTES: u64 = 16;
    const CLASS_ALIGN_BYTES: u64 = 8;

    /// A `ProgramCodegen` with `CLASS_ID` registered as `{ i64, i64 }`
    /// and a one-pointer-parameter function declared.
    fn cg_with_class<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> (ProgramCodegen<'ctx, 'hir>, FunctionValue<'ctx>) {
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
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let f = cg.mcg.module.add_function(
            "takes_ptr",
            context.void_type().fn_type(&[ptr_ty.into()], false),
            None,
        );
        (cg, f)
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

    /// An `own<Klass>` slot carries both layout projections, each with
    /// the class's real number — presence alone would pass even if the
    /// two were swapped or read off the wrong type.
    #[test]
    fn test_apply_owned_class_param_carries_the_class_size_and_alignment() {
        let context = Context::create();
        let hir = HirProgram::default();
        let (cg, f) = cg_with_class(&context, &hir);
        let p = param(HirType::HeapOwned(Box::new(HirType::User(CLASS_ID))));
        apply(&cg, f, &[p]).expect("apply must succeed");
        let ir = cg.mcg.module.print_to_string().to_string();
        assert!(
            ir.contains(&format!("dereferenceable({CLASS_SIZE_BYTES})")),
            "the slot must promise exactly the class's ABI size; got:\n{ir}"
        );
        assert!(
            ir.contains(&format!("align {CLASS_ALIGN_BYTES}")),
            "the slot must state exactly the class's ABI alignment; got:\n{ir}"
        );
        cg.mcg.module.verify().expect("module must verify");
    }

    /// A `weak<T>` payload may already have been freed. Neither
    /// projection may be stamped: `dereferenceable` would be UB on a
    /// speculative load, and the alignment claim would rest on a pointee
    /// this filter deliberately refuses to reason about.
    #[test]
    fn test_apply_weak_param_stamps_neither_projection() {
        let context = Context::create();
        let hir = HirProgram::default();
        let (cg, f) = cg_with_class(&context, &hir);
        let p = param(HirType::HeapWeak(Box::new(HirType::User(CLASS_ID))));
        apply(&cg, f, &[p]).expect("apply must succeed");
        let ir = cg.mcg.module.print_to_string().to_string();
        assert!(
            !ir.contains("dereferenceable") && !ir.contains("align "),
            "a weak param must carry no layout projection; got:\n{ir}"
        );
    }

    /// Without sema's `nonnull` stamp there is no liveness evidence to
    /// project, so the slot stays bare even though its layout is known.
    #[test]
    fn test_apply_param_without_nonnull_stamp_is_skipped() {
        let context = Context::create();
        let hir = HirProgram::default();
        let (cg, f) = cg_with_class(&context, &hir);
        let p = HirParameter {
            ty: HirType::HeapOwned(Box::new(HirType::User(CLASS_ID))),
            ..Default::default()
        };
        apply(&cg, f, &[p]).expect("apply must succeed");
        let ir = cg.mcg.module.print_to_string().to_string();
        assert!(
            !ir.contains("dereferenceable") && !ir.contains("align "),
            "an unstamped param must carry no layout projection; got:\n{ir}"
        );
    }

    /// A pointee this codegen cannot resolve supplies no layout, so
    /// nothing is stamped rather than a guessed size or alignment.
    #[test]
    fn test_apply_unresolved_pointee_stamps_nothing() {
        let context = Context::create();
        let hir = HirProgram::default();
        let (cg, f) = cg_with_class(&context, &hir);
        let p = param(HirType::HeapOwned(Box::new(HirType::User(TypeId::new(99)))));
        apply(&cg, f, &[p]).expect("apply must succeed");
        let ir = cg.mcg.module.print_to_string().to_string();
        assert!(
            !ir.contains("dereferenceable") && !ir.contains("align "),
            "an unresolved pointee must stamp nothing; got:\n{ir}"
        );
    }
}
