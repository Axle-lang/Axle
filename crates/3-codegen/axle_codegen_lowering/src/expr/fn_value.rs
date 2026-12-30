//! `HirExprKind::FnValue(fid)` — a first-class function value.
//!
//! Every function value lowers to the uniform fat pointer
//! `{ ptr code, ptr env }` (see
//! [`crate::types::HirTypeMapper::closure_fat_type`]).
//! Stage 0 captures nothing, so the `env` half is always null.
//!
//! The `code` half must always be a code pointer under the closure ABI
//! (`ret (params…, ptr env)` — the env is the trailing parameter), so the
//! indirect-call site can invoke any function value through one fixed
//! signature. Two cases produce it:
//!
//! * a **hoisted lambda** (`closure_env.is_some()`) already has the
//!   closure ABI baked into its real signature — its `Function` is
//!   the code pointer directly;
//! * a **named top-level function** used as a value has a bare signature
//!   with no env slot, so codegen synthesises a one-per-target internal
//!   *adapter* `ret (params…, ptr env)` that ignores the trailing `env`
//!   and forwards to the real function. The adapter is emitted at most
//!   once (keyed by `FunctionId`); a second `FnValue` of the same
//!   function reuses it.

use axle_common::abi::symbol;
use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;

use axle_codegen_llvm_kernel::calls::{CallArgs, FnParams};
use axle_codegen_llvm_kernel::ir::{Function, Pointer, Value};
use axle_codegen_llvm_kernel::regions::{SynthFn, SynthFnPlan};
use axle_codegen_llvm_kernel::{calls, downcast};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels::{LL_CALL, LL_ENTRY_BB};
use crate::read;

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
pub(crate) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fid: FunctionId,
    ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    if matches!(ty, HirType::Function(sig) if sig.abi.is_thin()) {
        return Ok(cg.resolve_function(fid)?.address().into());
    }
    let code = code_pointer(cg, fid)?;
    let null_env = cg.ir().const_null();
    // Both halves are constants (a function address + a null pointer),
    // so the fat value is a constant aggregate — no builder instruction.
    let fat = cg
        .mcg
        .type_mapper
        .closure_fat_type()
        .try_const_fields(&[code.into(), null_env.into()])?;
    Ok(fat.into())
}

/// The env-leading code pointer for `fid`: the function itself when it
/// already carries the closure ABI, otherwise a synthesised adapter.
fn code_pointer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fid: FunctionId,
) -> Result<Pointer<'ctx>, CodegenError> {
    let carries_env = read::function::definition(cg, fid)
        .map(|f| f.closure_env.is_some())
        .ok_or_else(|| internal_err(msg::function_not_registered(fid)))?;
    if carries_env {
        return Ok(cg.resolve_function(fid)?.address());
    }
    Ok(adapter_for(cg, fid)?.address())
}

/// Get (emitting once) the closure-ABI adapter for a bare named
/// function. The adapter's signature is the real function's signature
/// with an extra trailing `ptr env`; its body ignores `env` and
/// forwards the leading arguments to the real function.
fn adapter_for<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fid: FunctionId,
) -> Result<Function<'ctx>, CodegenError> {
    let name = symbol::fnval_adapter_name(u32::from(fid));
    if let Some(existing) = cg.mcg.module.function(&name) {
        return Ok(existing);
    }

    let real_fn = cg.resolve_function(fid)?;
    let real_ty = real_fn.repr();

    // Append the opaque `ptr env` after the real parameter list. Reusing
    // the real fn's LLVM param/return types (rather than re-deriving from
    // the HIR) guarantees the adapter's forwarding call matches the
    // callee ABI exactly.
    let real_params = real_ty.params();
    let mut adapter_params = FnParams::with_capacity(real_params.len() + 1);
    for ty in real_params.iter().copied() {
        adapter_params.push(ty);
    }
    adapter_params.push(cg.pointer_type());
    let adapter_ty = match real_ty.returns() {
        Some(ret) => adapter_params.fn_type(ret),
        None => adapter_params.fn_type_void(cg.types()),
    };

    // Deliberately not `ModuleCg::declare_function`: the adapter is addressed
    // only by its `Function`, never a HIR `FunctionId`, so it must stay
    // out of the frozen `mcg.functions` index — a push there would shift every
    // `FunctionId` pass 3 relies on.
    cg.emit_under_fresh_state(|cg| {
        let synth = SynthFn::open(
            &cg.ir(),
            &cg.mcg.module,
            SynthFnPlan {
                name: &name,
                signature: adapter_ty,
                entry: LL_ENTRY_BB,
            },
        )?;
        let adapter = synth.function();

        // Forward every real parameter (adapter slots 0..n), skipping the
        // ignored trailing env at slot n.
        let mut forwarded = CallArgs::with_capacity(real_params.len());
        for i in 0..real_params.len() {
            forwarded.push(calls::nth_param(adapter, i)?);
        }
        let site = cg.ir().call(real_fn, &forwarded, LL_CALL)?;
        match downcast::call_site_basic(site) {
            Some(v) => cg.ir().ret(Some(v))?,
            None => cg.ir().ret(None)?,
        };

        Ok(synth.close(&cg.ir()))
    })
}
