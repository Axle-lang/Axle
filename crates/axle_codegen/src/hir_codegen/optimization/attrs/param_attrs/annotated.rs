//! `noalias` parameter attribute — pure projection of the sema-stamped
//! `HirParameter.abi_attrs.noalias`.
//!
//! The boolean is decided once in sema
//! (`axle_sema::hir_analyses::param_abi_attrs`): it OR-es the explicit
//! source `@noalias` annotation with the structural "lone `own<T>`
//! pointer parameter" rule. Codegen does not re-derive it — it reads
//! the field and attaches LLVM `noalias` on every pointer-shaped slot
//! that carries it, the same `restrict`-style invariant LLVM's
//! vectoriser uses to emit SIMD loops instead of the scalar safe path.
//!
//! The attribute is silently skipped when the parameter doesn't lower
//! to a pointer (an `i32` slot with the flag has nothing to apply to)
//! — `noalias` is only meaningful on a pointer-shaped LLVM slot.

use crate::hir_codegen::ctx::attr;
use axle_hir::HirParameter;
use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::FunctionValue;

/// Apply the `noalias` attribute to every parameter sema stamped with
/// `abi_attrs.noalias`. Public entry point used by `functions::declare`.
/// No-op when no parameter carries the flag.
pub(in crate::hir_codegen) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    params: &[HirParameter],
) {
    for (i, p) in params.iter().enumerate() {
        if p.abi_attrs.noalias {
            apply_noalias_if_pointer(context, llvm_fn, i);
        }
    }
}

/// Attach the LLVM `noalias` attribute to parameter `index` when
/// the LLVM type is a pointer. Anything else (the flag landed on a
/// non-pointer slot) silently no-ops — the attribute is only
/// meaningful on pointer-shaped slots.
fn apply_noalias_if_pointer<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    index: usize,
) {
    let Some(param_value) = llvm_fn.get_nth_param(index as u32) else {
        return;
    };
    if !matches!(param_value.get_type(), BasicTypeEnum::PointerType(_)) {
        return;
    }
    attr::api::add_param_enum(context, llvm_fn, index, attr::names::PARAM_NOALIAS);
}
