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
