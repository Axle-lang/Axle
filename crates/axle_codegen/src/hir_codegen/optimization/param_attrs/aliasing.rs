//! `noalias` on Owned parameters.
//!
//! Audit item 3.2.4. Today the legacy `hir_codegen::param_attrs::apply`
//! emits `noalias` only when the user wrote the explicit `@noalias`
//! annotation. P1.2 widens that to every `OwnershipKind::Owned`
//! parameter: an `own<T>` Axle parameter transfers unique ownership
//! to the callee, so two arguments at one call site cannot share a
//! pointer (the borrow / ownership checker rules out the consume-twice
//! shape statically).
//!
//! `nocapture` (audit 3.2.10) is gated on the per-param escape
//! analysis landing in P4.4 — until that analysis exists, emitting
//! `nocapture` blindly would risk lying to LLVM. Stub left in place
//! for P4.4 to populate.

use axle_common::OwnershipKind;
use axle_hir::HirParameter;
use inkwell::attributes::AttributeLoc;
use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::FunctionValue;

/// Apply `noalias` to every `own<T>` parameter that lowers to a
/// pointer. No-op when the param is a value type (Axle silently
/// accepts `own<i32>` even though the LLVM lowering loses the
/// information — same convention as `param_attrs::apply` for the
/// legacy `@noalias`).
pub(crate) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    params: &[HirParameter],
) {
    for (i, p) in params.iter().enumerate() {
        if !is_owned_pointer(p, llvm_fn, i) {
            continue;
        }
        // The legacy `param_attrs::apply` already emits `noalias`
        // for `p.noalias == true`; LLVM tolerates re-application
        // (idempotent), so we skip the dedup check.
        add_param_enum_attr(context, llvm_fn, i, "noalias");
    }
}

fn is_owned_pointer<'ctx>(
    p: &HirParameter,
    llvm_fn: FunctionValue<'ctx>,
    index: usize,
) -> bool {
    if !matches!(p.ownership, OwnershipKind::Owned) {
        return false;
    }
    let Some(param_value) = llvm_fn.get_nth_param(index as u32) else {
        return false;
    };
    matches!(param_value.get_type(), BasicTypeEnum::PointerType(_))
}

fn add_param_enum_attr<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    index: usize,
    name: &str,
) {
    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id(name);
    if kind == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind, 0);
    llvm_fn.add_attribute(AttributeLoc::Param(index as u32), attr);
}
