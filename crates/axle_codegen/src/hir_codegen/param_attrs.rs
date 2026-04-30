//! Per-parameter LLVM attributes derived from HIR-level metadata.
//!
//! Today this lives entirely around `@noalias` (audit
//! `axle_simd_spec.md` Phase 1): when the user declares
//! `fn copy(@noalias src : i32[], @noalias dst : i32[])` they
//! promise the two pointers don't overlap, the same invariant C's
//! `restrict` enables. LLVM's vectoriser then emits proper SIMD
//! loops instead of falling back to the scalar safe path.
//!
//! The hint is silently ignored when the parameter doesn't lower
//! to a pointer (an `i32` parameter with `@noalias` makes no sense
//! at the LLVM level) — sema can't easily reject the misuse
//! because the lowering decides when to box, so we treat the
//! mismatch as "the hint had nothing to apply to" rather than an
//! error.

use axle_hir::HirParameter;
use inkwell::attributes::AttributeLoc;
use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::FunctionValue;

/// Apply every parameter-level attribute the HIR encodes onto the
/// matching LLVM function parameter. Public entry point used by
/// `functions::declare`. No-op when no parameter carries any flag.
pub(super) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    params: &[HirParameter],
) {
    for (i, p) in params.iter().enumerate() {
        if p.noalias {
            apply_noalias_if_pointer(context, llvm_fn, i);
        }
    }
}

/// Attach the LLVM `noalias` attribute to parameter `index` when
/// the LLVM type is a pointer. Anything else (the user wrote
/// `@noalias` on an `i32`) silently no-ops — the attribute is
/// only meaningful on pointer-shaped slots.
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
    add_param_enum_attribute(context, llvm_fn, index, "noalias");
}

/// Centralise the `get_named_enum_kind_id` lookup. On a miss
/// (LLVM build without that attribute kind) we silently skip
/// rather than fail codegen — the function stays valid, just
/// without the optimisation hint.
fn add_param_enum_attribute<'ctx>(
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
