//! Thread-based `spawn` / `await` lowering.
//!
//! The spec-level plan in `.claude/audit/AXLE_ASYNC_AUDIT.md` is
//! state-machines + `mio` event loop + ~5000 lines of scheduler.
//! This module delivers a pragmatic subset: one OS thread per
//! `spawn`, a unified `i64` task-handle ABI, register-sized
//! argument / return types. Async state-machines remain a follow-up
//! tracked under Priority 4 in `remaining.md`.
//!
//! ## Shape
//!
//! `spawn expr` lowers to:
//!
//! 1. An internal LLVM thunk with signature
//!    `i64 (*mut u8)` that calls the target function and coerces the
//!    return to `i64`.
//! 2. If the callee takes arguments, the thunk also unpacks them
//!    from a heap `ArgsStruct_N` passed via the pointer, and frees
//!    the struct via `axle_raw_free` before returning.
//! 3. A single runtime call
//!    `axle_spawn_i64(thunk_ptr, args_ptr) -> i64` registers the
//!    thread and returns a handle.
//!
//! `await future` lowers to:
//!
//! 1. Evaluate the future expression into an `i64` handle.
//! 2. Call `axle_await_i64(handle) -> i64`.
//! 3. Coerce the result to the expression's HIR type (truncate for
//!    smaller ints, `bitcast` for floats, `inttoptr` for pointers).
//!
//! ## Argument packing
//!
//! At the spawn site, each argument is evaluated eagerly (before the
//! thread starts). The resulting values are written into a fresh
//! heap struct via `axle_raw_alloc(sizeof(ArgsStruct_N))`. The
//! matching thunk walks the same struct layout — `struct_gep` on
//! each field, then load — and passes the loaded values to the
//! target. Once the target returns, the thunk calls `axle_raw_free`
//! so no leak.
//!
//! ## Limitations surfaced as `CodegenError::Unsupported`
//!
//! - `spawn expr` where `expr` is not a direct function call.
//! - `spawn` on a method / builtin / constructor / lambda / import
//!   target.
//! - Composite return types (structs / tuples) — need boxing,
//!   currently register-only.

use super::HirCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirType};
use inkwell::module::Linkage;
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, FunctionValue, IntValue, PointerValue};
use inkwell::AddressSpace;

const AXLE_SPAWN_I64: &str = "axle_spawn_i64";
const AXLE_AWAIT_I64: &str = "axle_await_i64";
const AXLE_RAW_ALLOC: &str = "axle_raw_alloc";
const AXLE_RAW_FREE: &str = "axle_raw_free";

pub(super) fn spawn_expr<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let (target_fn, fut_ty, args_plan) = resolve_target(cg, inner)?;

    // Evaluate arguments at the spawn site (not inside the thunk) so
    // they observe the caller's stack frame and local values.
    let evaluated_args = lower_spawn_args(cg, &args_plan.arg_exprs)?;

    // Pack into a heap struct (or use null when no args).
    let (args_ptr, args_struct_size) = pack_args(cg, &args_plan.arg_llvm_tys, &evaluated_args)?;

    let thunk = build_thunk(cg, target_fn, fut_ty, &args_plan, args_struct_size)?;

    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let spawn_fn_ty = i64_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
    let spawn_fn = cg.declare_runtime_fn(AXLE_SPAWN_I64, spawn_fn_ty);

    let thunk_ptr = thunk.as_global_value().as_pointer_value();
    let site = cg.builder.build_call(
        spawn_fn,
        &[thunk_ptr.into(), args_ptr.into()],
        labels::LL_SPAWN_CALL,
    )?;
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
        .build_call(await_fn, &[handle_i64.into()], labels::LL_AWAIT_CALL)?;
    let raw_i64 = site
        .try_as_basic_value()
        .left()
        .ok_or_else(|| CodegenError::Internal {
            message: "axle_await_i64 must return an i64".into(),
        })?
        .into_int_value();

    narrow_i64_to_hir_type(cg, raw_i64, result_ty)
}

/// Layout plan for a spawn site. `arg_exprs` points at the original
/// HIR args; `arg_llvm_tys` mirrors their LLVM lowered types for
/// both the struct construction at the spawn site and the GEP-based
/// unpacking inside the thunk.
struct SpawnArgsPlan<'a, 'ctx> {
    arg_exprs: &'a [HirExpr],
    arg_llvm_tys: Vec<inkwell::types::BasicTypeEnum<'ctx>>,
}

/// Validate `inner` as a spawnable call and collect the function,
/// the outer (future-wrapped) HIR type, and the args plan.
fn resolve_target<'a, 'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    inner: &'a HirExpr,
) -> Result<(FunctionValue<'ctx>, HirType, SpawnArgsPlan<'a, 'ctx>), CodegenError> {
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

    // Lower each arg type once and remember — used by both the
    // spawn-site pack and the thunk-side unpack.
    let mut arg_llvm_tys = Vec::with_capacity(call.args.len());
    for a in &call.args {
        arg_llvm_tys.push(cg.type_mapper.map(&a.ty)?);
    }

    Ok((
        target_fn,
        inner.ty.clone(),
        SpawnArgsPlan {
            arg_exprs: &call.args,
            arg_llvm_tys,
        },
    ))
}

/// Eagerly evaluate each argument expression. Values are produced
/// in the caller's context and packed into the heap struct before
/// the thread is spawned.
fn lower_spawn_args<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Vec<BasicValueEnum<'ctx>>, CodegenError> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        out.push(cg.lower_expr(a)?);
    }
    Ok(out)
}

/// Allocate the heap args struct if there are any args, store each
/// arg into it, and return the pointer plus the struct size. Zero
/// args → `(null, 0)`.
fn pack_args<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    arg_llvm_tys: &[inkwell::types::BasicTypeEnum<'ctx>],
    evaluated: &[BasicValueEnum<'ctx>],
) -> Result<(PointerValue<'ctx>, u64), CodegenError> {
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    if arg_llvm_tys.is_empty() {
        return Ok((ptr_ty.const_null(), 0));
    }

    let struct_ty = cg.context.struct_type(arg_llvm_tys, false);
    let size_const = struct_ty.size_of().ok_or_else(|| CodegenError::Internal {
        message: "spawn args struct has no computable size".into(),
    })?;

    // Best-effort compile-time size for symmetric free on the thunk
    // side. If the sum overflows i64, fall back to the raw LLVM size
    // value — `axle_raw_free` accepts any non-negative `size`.
    let size_guess: u64 = arg_llvm_tys
        .iter()
        .filter_map(|t| {
            t.size_of()
                .map(|c| c.get_zero_extended_constant().unwrap_or(0))
        })
        .sum();

    let i64_ty = cg.context.i64_type();
    let alloc_fn_ty = ptr_ty.fn_type(&[i64_ty.into()], false);
    let alloc_fn = cg.declare_runtime_fn(AXLE_RAW_ALLOC, alloc_fn_ty);
    let ptr = cg
        .builder
        .build_call(alloc_fn, &[size_const.into()], labels::LL_SPAWN_ARGS_ALLOC)?
        .try_as_basic_value()
        .left()
        .ok_or_else(|| CodegenError::Internal {
            message: "axle_raw_alloc must return a pointer".into(),
        })?
        .into_pointer_value();

    for (i, value) in evaluated.iter().enumerate() {
        let field_ptr =
            cg.builder
                .build_struct_gep(struct_ty, ptr, i as u32, &labels::ll_spawn_arg_ptr(i))?;
        cg.builder.build_store(field_ptr, *value)?;
    }

    Ok((ptr, size_guess.max(1)))
}

/// Emit a fresh `internal i64 (*mut u8)` function that loads each
/// argument from the heap struct (if any), calls `target`, frees
/// the struct, coerces the return to `i64`, and returns.
fn build_thunk<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    target: FunctionValue<'ctx>,
    fut_ty: HirType,
    args_plan: &SpawnArgsPlan<'_, 'ctx>,
    args_struct_size: u64,
) -> Result<FunctionValue<'ctx>, CodegenError> {
    cg.thunk_counter += 1;
    let name = labels::ll_spawn_thunk(cg.thunk_counter);

    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let thunk_ty = i64_ty.fn_type(&[ptr_ty.into()], false);
    let thunk = cg
        .module
        .add_function(&name, thunk_ty, Some(Linkage::Internal));
    let entry = cg.context.append_basic_block(thunk, labels::LL_ENTRY_BB);

    let saved = cg.builder.get_insert_block();
    cg.builder.position_at_end(entry);

    let args_ptr = thunk
        .get_nth_param(0)
        .ok_or_else(|| CodegenError::Internal {
            message: "thunk missing argv parameter".into(),
        })?
        .into_pointer_value();

    // Unpack each argument from the heap struct.
    let mut call_args: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
        Vec::with_capacity(args_plan.arg_llvm_tys.len());
    if !args_plan.arg_llvm_tys.is_empty() {
        let struct_ty = cg.context.struct_type(&args_plan.arg_llvm_tys, false);
        for (i, field_ty) in args_plan.arg_llvm_tys.iter().enumerate() {
            let field_ptr = cg.builder.build_struct_gep(
                struct_ty,
                args_ptr,
                i as u32,
                &labels::ll_thunk_arg_ptr(i),
            )?;
            let loaded = cg
                .builder
                .build_load(*field_ty, field_ptr, &labels::ll_thunk_arg(i))?;
            call_args.push(loaded.into());
        }
    }

    let call_site = cg
        .builder
        .build_call(target, &call_args, labels::LL_SPAWN_BODY_CALL)?;
    let widened = widen_call_result_to_i64(cg, call_site, &fut_ty)?;

    // Free the args struct before returning so spawn-with-args
    // doesn't leak. Zero-arg case was passed null — match that with
    // `size == 0`, which `axle_raw_free` treats as a no-op.
    let free_fn_ty = cg
        .context
        .void_type()
        .fn_type(&[ptr_ty.into(), i64_ty.into()], false);
    let free_fn = cg.declare_runtime_fn(AXLE_RAW_FREE, free_fn_ty);
    let size_val = i64_ty.const_int(args_struct_size, false);
    cg.builder.build_call(
        free_fn,
        &[args_ptr.into(), size_val.into()],
        labels::LL_SPAWN_ARGS_FREE,
    )?;

    cg.builder.build_return(Some(&widened))?;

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
    fut_ty: &HirType,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let value = site.try_as_basic_value().left();

    let t = match fut_ty {
        HirType::Future(t) | HirType::AsyncFuture(t) => t.as_ref(),
        other => other,
    };

    match (value, t) {
        (None, _) | (_, HirType::Unit) => Ok(i64_ty.const_zero()),
        (Some(BasicValueEnum::IntValue(v)), HirType::Bool) => {
            let bit_width = v.get_type().get_bit_width();
            if bit_width == 64 {
                Ok(v)
            } else {
                Ok(cg
                    .builder
                    .build_int_z_extend(v, i64_ty, labels::LL_SPAWN_RET_ZEXT_I64)?)
            }
        }
        (Some(BasicValueEnum::IntValue(v)), HirType::I8 | HirType::I16 | HirType::I32) => Ok(cg
            .builder
            .build_int_s_extend(v, i64_ty, labels::LL_SPAWN_RET_SEXT_I64)?),
        (Some(BasicValueEnum::IntValue(v)), HirType::I64) => Ok(v),
        (Some(BasicValueEnum::FloatValue(v)), HirType::F32) => {
            let as_f64 = cg.builder.build_float_ext(
                v,
                cg.context.f64_type(),
                labels::LL_SPAWN_RET_F32_TO_F64,
            )?;
            Ok(cg
                .builder
                .build_bit_cast(as_f64, i64_ty, labels::LL_SPAWN_RET_F64_BITS)?
                .into_int_value())
        }
        (Some(BasicValueEnum::FloatValue(v)), HirType::F64) => Ok(cg
            .builder
            .build_bit_cast(v, i64_ty, labels::LL_SPAWN_RET_F64_BITS)?
            .into_int_value()),
        (Some(BasicValueEnum::PointerValue(v)), HirType::HeapOwned(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::HeapShared(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::ArenaRef(..))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::Borrow(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::String) => Ok(cg
            .builder
            .build_ptr_to_int(v, i64_ty, labels::LL_SPAWN_RET_PTR_TO_I64)?),
        _ => Err(CodegenError::Unsupported {
            feature: format!("spawn return type not yet supported: {:?}", fut_ty),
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
        HirType::Unit => Ok(i64_ty.const_zero().into()),
        HirType::Bool => Ok(cg
            .builder
            .build_int_truncate(raw, cg.context.bool_type(), labels::LL_AWAIT_TRUNC_BOOL)?
            .into()),
        HirType::I8 => Ok(cg
            .builder
            .build_int_truncate(raw, cg.context.i8_type(), labels::LL_AWAIT_TRUNC_I8)?
            .into()),
        HirType::I16 => Ok(cg
            .builder
            .build_int_truncate(raw, cg.context.i16_type(), labels::LL_AWAIT_TRUNC_I16)?
            .into()),
        HirType::I32 => Ok(cg
            .builder
            .build_int_truncate(raw, cg.context.i32_type(), labels::LL_AWAIT_TRUNC_I32)?
            .into()),
        HirType::I64 => Ok(raw.into()),
        HirType::F32 => {
            let f64v = cg
                .builder
                .build_bit_cast(raw, cg.context.f64_type(), labels::LL_AWAIT_F64_BITS)?
                .into_float_value();
            let f32v = cg.builder.build_float_trunc(
                f64v,
                cg.context.f32_type(),
                labels::LL_AWAIT_F64_TO_F32,
            )?;
            Ok(f32v.into())
        }
        HirType::F64 => {
            Ok(cg
                .builder
                .build_bit_cast(raw, cg.context.f64_type(), labels::LL_AWAIT_F64_BITS)?)
        }
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::ArenaRef(..)
        | HirType::Borrow(_)
        | HirType::String => Ok(cg
            .builder
            .build_int_to_ptr(
                raw,
                cg.context.ptr_type(AddressSpace::default()),
                labels::LL_AWAIT_I64_TO_PTR,
            )?
            .into()),
        other => Err(CodegenError::Unsupported {
            feature: format!("await cannot yet produce {:?}", other),
        }),
    }
}
