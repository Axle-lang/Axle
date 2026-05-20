//! `noalias` on Owned parameters.
//!
//! The sibling `param_attrs::annotated::apply` only emits `noalias` when
//! the user wrote the explicit `@noalias` annotation. This module
//! widens the attribute to every `OwnershipKind::Owned` parameter:
//! an `own<T>` Axle parameter transfers unique ownership to the
//! callee, so two arguments at one call site cannot share a pointer
//! — the ownership checker rules out the consume-twice shape
//! statically.
//!
//! `nocapture` would also fit on `own<T>` pointers but is gated on a
//! per-param escape analysis we don't run yet; emitting it blindly
//! would lie to LLVM. The hook is left in place for that analysis
//! to populate.

use crate::hir_codegen::ctx::attr;
use axle_common::OwnershipKind;
use axle_hir::HirParameter;
use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::FunctionValue;

/// Apply `noalias` to every `own<T>` parameter that lowers to a
/// pointer. No-op when the param is a value type (Axle silently
/// accepts `own<i32>` even though the LLVM lowering loses the
/// information — same convention as `param_attrs::annotated::apply`
/// for the user-flagged `@noalias`).
pub(in crate::hir_codegen) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    params: &[HirParameter],
) {
    for (i, p) in params.iter().enumerate() {
        if !is_owned_pointer(p, llvm_fn, i) {
            continue;
        }
        // `param_attrs::annotated::apply` already emits `noalias` when
        // the user wrote `@noalias`; LLVM tolerates re-application
        // (idempotent), so we skip the dedup check here.
        attr::api::add_param_enum(context, llvm_fn, i, attr::names::PARAM_NOALIAS);
    }
}

fn is_owned_pointer(p: &HirParameter, llvm_fn: FunctionValue, index: usize) -> bool {
    if !matches!(p.ownership, OwnershipKind::Owned) {
        return false;
    }
    let Some(param_value) = llvm_fn.get_nth_param(index as u32) else {
        return false;
    };
    matches!(param_value.get_type(), BasicTypeEnum::PointerType(_))
}
