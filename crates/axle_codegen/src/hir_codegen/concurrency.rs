//! Thread-based `spawn` / `await` lowering (MVP).
//!
//! The spec-level plan in `.claude/audit/AXLE_ASYNC_AUDIT.md` is
//! state-machines + `mio` event loop + ~5000 lines of scheduler.
//! This module delivers a pragmatic subset: one OS thread per
//! `spawn`, a unified `i64` task-handle ABI, primitive-only return
//! types. Closures / captures / async state-machines are follow-ups
//! tracked under Priority 5 in `remaining.md`.
//!
//! ## Shape
//!
//! `spawn expr` lowers to:
//!
//! 1. An internal LLVM thunk with signature `i64 ()` that calls the
//!    target function with the arguments already evaluated at the
//!    spawn site, coerces the return to `i64`, and returns it.
//! 2. A single runtime call `axle_spawn_i64(thunk_ptr) -> i64` that
//!    registers the thread and returns a handle.
//!
//! `await future` lowers to:
//!
//! 1. Evaluate the future expression into an `i64` handle.
//! 2. Call `axle_await_i64(handle) -> i64`.
//! 3. Coerce the result to the expression's HIR type (truncate for
//!    smaller ints, `bitcast` for floats, `inttoptr` for pointers).
//!
//! ## Limitations surfaced as `CodegenError::Unsupported`
//!
//! - `spawn expr` where `expr` is not a direct function call.
//! - Spawning a function that takes any arguments (no closure
//!   conversion yet — the thunk can't carry the argv).
//! - Return types other than `void` / bool / `i8-i64` / `f32` /
//!   `f64` / simple pointers. Composite returns (structs, tuples)
//!   don't fit in one register and need boxing.

use super::HirCodegen;
use crate::error::CodegenError;
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirType};
use inkwell::module::Linkage;
use inkwell::values::{BasicValueEnum, FunctionValue, IntValue};
use inkwell::AddressSpace;

const AXLE_SPAWN_I64: &str = "axle_spawn_i64";
const AXLE_AWAIT_I64: &str = "axle_await_i64";

pub(super) fn spawn_expr<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let (target_fn, inner_ty) = resolve_target(cg, inner)?;
    let thunk = build_thunk(cg, target_fn, inner_ty.clone())?;

    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let spawn_fn_ty = i64_ty.fn_type(&[ptr_ty.into()], false);
    let spawn_fn = cg.declare_runtime_fn(AXLE_SPAWN_I64, spawn_fn_ty);

    let thunk_ptr = thunk.as_global_value().as_pointer_value();
    let site = cg
        .builder
        .build_call(spawn_fn, &[thunk_ptr.into()], "spawn_call")?;
    site.try_as_basic_value()
        .left()
        .ok_or_else(|| CodegenError::Internal {
            message: "axle_spawn_i64 must return an i64".into(),
        })
}

pub(super) fn await_expr<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    fut: &HirExpr,
    _timeout: Option<&HirExpr>,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let handle = cg.lower_expr(fut)?;
    let handle_i64 = handle.into_int_value();

    let i64_ty = cg.context.i64_type();
    let await_fn_ty = i64_ty.fn_type(&[i64_ty.into()], false);
    let await_fn = cg.declare_runtime_fn(AXLE_AWAIT_I64, await_fn_ty);

    let site = cg
        .builder
        .build_call(await_fn, &[handle_i64.into()], "await_call")?;
    let raw_i64 = site
        .try_as_basic_value()
        .left()
        .ok_or_else(|| CodegenError::Internal {
            message: "axle_await_i64 must return an i64".into(),
        })?
        .into_int_value();

    narrow_i64_to_hir_type(cg, raw_i64, result_ty)
}

/// Extract the call target and the inner expression's type from a
/// `HirExprKind::Call(...)`. Other shapes are rejected — we have no
/// closure support yet and can't spin up an arbitrary expression on
/// a thread without capturing its free variables.
fn resolve_target<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<(FunctionValue<'ctx>, HirType), CodegenError> {
    let call = match &inner.kind {
        HirExprKind::Call(c) => c,
        _ => {
            return Err(CodegenError::Unsupported {
                feature:
                    "spawn expression must be a direct function call — closure capture not yet implemented"
                        .into(),
            });
        }
    };
    if !call.args.is_empty() {
        return Err(CodegenError::Unsupported {
            feature: "spawn with arguments — pass state through channels for now".into(),
        });
    }
    let fid = match call.target {
        HirCallTarget::Function(fid) => fid,
        HirCallTarget::Constructor(_)
        | HirCallTarget::Method { .. }
        | HirCallTarget::Builtin(_)
        | HirCallTarget::Lambda(_)
        | HirCallTarget::Import(_) => {
            return Err(CodegenError::Unsupported {
                feature: "spawn only supports top-level functions in this MVP".into(),
            });
        }
    };
    let target_fn = cg.resolve_function(fid)?;
    Ok((target_fn, inner.ty.clone()))
}

/// Emit a fresh `internal i64 () *@__axle_spawn_thunk_N` function
/// that calls `target`, coerces its return to `i64`, and returns.
fn build_thunk<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    target: FunctionValue<'ctx>,
    inner_ty: HirType,
) -> Result<FunctionValue<'ctx>, CodegenError> {
    cg.thunk_counter += 1;
    let name = format!("__axle_spawn_thunk_{}", cg.thunk_counter);

    let i64_ty = cg.context.i64_type();
    let thunk_ty = i64_ty.fn_type(&[], false);
    let thunk = cg.module.add_function(&name, thunk_ty, Some(Linkage::Internal));
    let entry = cg.context.append_basic_block(thunk, "entry");

    // Snapshot the outer builder position so emitting the thunk
    // doesn't disturb whatever the caller was lowering.
    let saved = cg.builder.get_insert_block();
    cg.builder.position_at_end(entry);

    let call_site = cg.builder.build_call(target, &[], "spawn_body_call")?;
    let widened = widen_call_result_to_i64(cg, call_site, &inner_ty)?;
    cg.builder.build_return(Some(&widened))?;

    // Restore the outer builder so the rest of the spawn-site lowering
    // continues to emit into the right basic block.
    if let Some(block) = saved {
        cg.builder.position_at_end(block);
    }
    Ok(thunk)
}

/// Convert whatever the target's call site produced into an `i64`
/// suitable for the runtime's uniform thread-handle ABI.
fn widen_call_result_to_i64<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    site: inkwell::values::CallSiteValue<'ctx>,
    inner_ty: &HirType,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let value = site.try_as_basic_value().left();

    // The HIR type the caller sees is `Future<T>` — unwrap.
    let t = match inner_ty {
        HirType::Future(t) | HirType::AsyncFuture(t) => t.as_ref(),
        // Any other shape is the expression's own type (e.g. when
        // `spawn` wraps a pre-future expression). Treat as-is.
        other => other,
    };

    match (value, t) {
        (None, _) | (_, HirType::Unit) => Ok(i64_ty.const_zero()),
        (Some(BasicValueEnum::IntValue(v)), HirType::Bool) => {
            let bit_width = v.get_type().get_bit_width();
            if bit_width == 64 {
                Ok(v)
            } else {
                Ok(cg.builder.build_int_z_extend(v, i64_ty, "zext_i64")?)
            }
        }
        (Some(BasicValueEnum::IntValue(v)), HirType::I8 | HirType::I16 | HirType::I32) => {
            Ok(cg.builder.build_int_s_extend(v, i64_ty, "sext_i64")?)
        }
        (Some(BasicValueEnum::IntValue(v)), HirType::I64) => Ok(v),
        (Some(BasicValueEnum::FloatValue(v)), HirType::F32) => {
            // f32 → f64 → bitcast i64 (matches the inverse in narrow).
            let as_f64 = cg.builder.build_float_ext(
                v,
                cg.context.f64_type(),
                "spawn_ret_f32_to_f64",
            )?;
            Ok(cg
                .builder
                .build_bit_cast(as_f64, i64_ty, "spawn_ret_f64_bits")?
                .into_int_value())
        }
        (Some(BasicValueEnum::FloatValue(v)), HirType::F64) => Ok(cg
            .builder
            .build_bit_cast(v, i64_ty, "spawn_ret_f64_bits")?
            .into_int_value()),
        (Some(BasicValueEnum::PointerValue(v)), HirType::HeapOwned(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::HeapShared(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::ArenaRef(..))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::Borrow(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::String) => Ok(cg
            .builder
            .build_ptr_to_int(v, i64_ty, "spawn_ret_ptr_to_i64")?),
        _ => Err(CodegenError::Unsupported {
            feature: format!(
                "spawn return type not yet supported: {:?}",
                inner_ty
            ),
        }),
    }
}

/// Inverse of [`widen_call_result_to_i64`]: convert the `i64`
/// returned by `axle_await_i64` into a value of `target_ty`.
fn narrow_i64_to_hir_type<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    raw: IntValue<'ctx>,
    target_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();

    match target_ty {
        HirType::Unit => {
            // Discarded — callers of `await` on a `void` future place
            // the value in statement position.
            Ok(i64_ty.const_zero().into())
        }
        HirType::Bool => {
            let trunc = cg
                .builder
                .build_int_truncate(raw, cg.context.bool_type(), "trunc_bool")?;
            Ok(trunc.into())
        }
        HirType::I8 => Ok(cg
            .builder
            .build_int_truncate(raw, cg.context.i8_type(), "trunc_i8")?
            .into()),
        HirType::I16 => Ok(cg
            .builder
            .build_int_truncate(raw, cg.context.i16_type(), "trunc_i16")?
            .into()),
        HirType::I32 => Ok(cg
            .builder
            .build_int_truncate(raw, cg.context.i32_type(), "trunc_i32")?
            .into()),
        HirType::I64 => Ok(raw.into()),
        HirType::F32 => {
            let f64v = cg
                .builder
                .build_bit_cast(raw, cg.context.f64_type(), "await_f64_bits")?
                .into_float_value();
            let f32v = cg.builder.build_float_trunc(
                f64v,
                cg.context.f32_type(),
                "await_f64_to_f32",
            )?;
            Ok(f32v.into())
        }
        HirType::F64 => Ok(cg
            .builder
            .build_bit_cast(raw, cg.context.f64_type(), "await_f64_bits")?),
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::ArenaRef(..)
        | HirType::Borrow(_)
        | HirType::String => Ok(cg
            .builder
            .build_int_to_ptr(
                raw,
                cg.context.ptr_type(AddressSpace::default()),
                "await_i64_to_ptr",
            )?
            .into()),
        other => Err(CodegenError::Unsupported {
            feature: format!("await cannot yet produce {:?}", other),
        }),
    }
}
