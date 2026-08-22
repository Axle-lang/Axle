//! `HirExprKind::FnValue(fid)` — a first-class function value.
//!
//! Every function value lowers to the uniform fat pointer
//! `{ ptr code, ptr env }` (see
//! [`crate::hir_codegen::types::HirTypeMapper::closure_fat_type`]).
//! Stage 0 captures nothing, so the `env` half is always null.
//!
//! The `code` half must always be a code pointer under the closure ABI
//! (`ret (params…, ptr env)` — the env is the trailing parameter), so the
//! indirect-call site can invoke any function value through one fixed
//! signature. Two cases produce it:
//!
//! * a **hoisted lambda** (`closure_env.is_some()`) already has the
//!   closure ABI baked into its real signature — its `FunctionValue` is
//!   the code pointer directly;
//! * a **named top-level function** used as a value has a bare signature
//!   with no env slot, so codegen synthesises a one-per-target internal
//!   *adapter* `ret (params…, ptr env)` that ignores the trailing `env`
//!   and forwards to the real function. The adapter is emitted at most
//!   once (keyed by `FunctionId`); a second `FnValue` of the same
//!   function reuses it.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::call_site_basic;
use crate::hir_codegen::read;
use crate::labels::{LL_CALL, LL_ENTRY_BB};
use axle_common::abi::symbol;
use axle_hir::{FunctionId, HirType};
use inkwell::module::Linkage;
use inkwell::types::{BasicMetadataTypeEnum, BasicType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum};

/// Lower a `FnValue` into the shape its type asks for.
///
/// A **thin** value — one typed `extern "C" (…) => R` — is the function's
/// own address and nothing else: no adapter, no environment half. That is
/// the whole point of the type, because the address is about to be handed
/// to something outside this module which will call it with exactly the
/// parameters that were declared.
///
/// An **Axle** value is the fat `{ code, null_env }`, whose code half
/// carries the trailing-env convention every function value shares.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fid: FunctionId,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if matches!(ty, HirType::Function(sig) if sig.abi.is_thin()) {
        return Ok(cg
            .resolve_function(fid)?
            .as_global_value()
            .as_pointer_value()
            .into());
    }
    let code = code_pointer(cg, fid)?;
    let null_env = cg.ir().const_null();
    // Both halves are constants (a function address + a null pointer),
    // so the fat value is a constant aggregate — no builder instruction.
    let fat = cg
        .mcg
        .type_mapper
        .closure_fat_type()
        .const_named_struct(&[code.into(), null_env.into()]);
    Ok(fat.into())
}

/// The env-leading code pointer for `fid`: the function itself when it
/// already carries the closure ABI, otherwise a synthesised adapter.
fn code_pointer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fid: FunctionId,
) -> Result<inkwell::values::PointerValue<'ctx>, CodegenError> {
    let carries_env = read::function::definition(cg, fid)
        .map(|f| f.closure_env.is_some())
        .ok_or_else(|| internal_err(msg::function_not_registered(fid)))?;
    if carries_env {
        return Ok(cg
            .resolve_function(fid)?
            .as_global_value()
            .as_pointer_value());
    }
    Ok(adapter_for(cg, fid)?.as_global_value().as_pointer_value())
}

/// Get (emitting once) the closure-ABI adapter for a bare named
/// function. The adapter's signature is the real function's signature
/// with an extra trailing `ptr env`; its body ignores `env` and
/// forwards the leading arguments to the real function.
fn adapter_for<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fid: FunctionId,
) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
    let name = symbol::fnval_adapter_name(fid.0);
    if let Some(existing) = cg.mcg.module.get_function(&name) {
        return Ok(existing);
    }

    let real_fn = cg.resolve_function(fid)?;
    let real_ty = real_fn.get_type();

    // Append the opaque `ptr env` after the real parameter list. Reusing
    // the real fn's LLVM param/return types (rather than re-deriving from
    // the HIR) guarantees the adapter's forwarding call matches the
    // callee ABI exactly.
    let real_params = real_ty.get_param_types();
    let mut adapter_params: Vec<BasicMetadataTypeEnum<'ctx>> =
        Vec::with_capacity(real_params.len() + 1);
    adapter_params.extend(real_params.iter().copied());
    adapter_params.push(cg.opaque_ptr_type().into());
    let adapter_ty = match real_ty.get_return_type() {
        Some(ret) => ret.fn_type(&adapter_params, false),
        None => cg.context.void_type().fn_type(&adapter_params, false),
    };

    // Bypass `ModuleCg::declare_function`: the adapter is addressed only
    // by its `FunctionValue`, never a HIR `FunctionId`, so it must stay
    // out of the frozen `mcg.functions` index (a push there would shift
    // every `FunctionId.0` pass 3 relies on — mirrors the spawn thunk).
    let adapter = cg
        .mcg
        .module
        .add_function(&name, adapter_ty, Some(Linkage::Internal));

    // Emitting a fresh body must not disturb the caller's insertion
    // point: snapshot it, emit, restore (mirrors `concurrency::thunk`).
    let saved = cg.ir().insert_block();
    let entry = cg.ir().append_in(adapter, LL_ENTRY_BB);
    cg.ir().position(entry);

    // Forward every real parameter (adapter slots 0..n), skipping the
    // ignored trailing env at slot n.
    let mut forwarded: Vec<BasicMetadataValueEnum<'ctx>> = Vec::with_capacity(real_params.len());
    for i in 0..real_params.len() {
        let arg = adapter
            .get_nth_param(i as u32)
            .ok_or_else(|| internal_err(msg::param_index_missing(i)))?;
        forwarded.push(arg.into());
    }
    let site = cg.ir().call(real_fn, &forwarded, LL_CALL)?;
    match call_site_basic(site) {
        Some(v) => cg.ir().ret(Some(&v))?,
        None => cg.ir().ret(None)?,
    };

    if let Some(block) = saved {
        cg.ir().position(block);
    }
    Ok(adapter)
}
