//! `nonnull` + `noundef` parameter attributes — lowering only.
//!
//! The classification rule lives in sema
//! (`axle_sema::hir_builder::analysis::param_abi_attrs`) and is
//! stamped onto each [`HirParameter::abi_attrs`] before codegen
//! runs. This file reads the stamp and applies the matching LLVM
//! attributes; it does NOT inspect `HirType` itself — keeping the
//! decision in sema means the classification is testable without
//! standing up an LLVM context.
//!
//! `dereferenceable(N)` is intentionally deferred: it requires
//! `size_of(T)` for every pointee type, which the layout module
//! does not yet expose.

use crate::hir_codegen::ctx::attr;
use axle_hir::HirParameter;
use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::FunctionValue;

/// Apply `nonnull` / `noundef` to every parameter that supports them.
/// No-op when the LLVM build doesn't expose either attribute kind id.
pub(in crate::hir_codegen) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    params: &[HirParameter],
) {
    for (i, p) in params.iter().enumerate() {
        let Some(param_value) = llvm_fn.get_nth_param(i as u32) else {
            continue;
        };
        let is_ptr = matches!(param_value.get_type(), BasicTypeEnum::PointerType(_));

        if is_ptr && p.abi_attrs.nonnull {
            attr::api::add_param_enum(context, llvm_fn, i, attr::names::PARAM_NONNULL);
        }
        if p.abi_attrs.noundef {
            attr::api::add_param_enum(context, llvm_fn, i, attr::names::PARAM_NOUNDEF);
        }
    }
}
