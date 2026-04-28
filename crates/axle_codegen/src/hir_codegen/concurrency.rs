//! Thread-based `spawn` / `await` lowering.
//!
//! Pragmatic subset: one OS thread per `spawn`, a unified `i64`
//! task-handle ABI, register-sized argument / return types. Full
//! state-machine async (event loop + scheduler) is a follow-up.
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
//! ## Supported `spawn` shapes
//!
//! - `spawn fn(args)` — top-level free function (audit MVP).
//! - `spawn obj.method(args)` — class method (audit W5.6). The
//!   receiver is captured as `args[0]` per the method-call HIR
//!   contract and unpacked alongside the user args inside the
//!   thunk; no special receiver-capture path needed.
//! - `spawn new Class(args)` — allocates + ctor inside the thunk.
//!
//! ## Limitations surfaced as `CodegenError::Unsupported`
//!
//! - `spawn expr` where `expr` is not a call / `new` expression.
//! - `spawn builtin(args)` — see roadmap/remaining.md decision log.
//! - `spawn obj.method(args)` where `obj`'s class is a stdlib
//!   handle class (`AtomicInteger`, `UnboundedChannel`, …) —
//!   their methods use a distinct i32-handle ABI.
//! - `spawn` on a constructor / lambda / import call target.
//! - Composite return types (structs / tuples) — need boxing,
//!   currently register-only.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirType};
use inkwell::module::Linkage;
use inkwell::types::{BasicType, StructType};
use inkwell::values::{BasicValueEnum, FunctionValue, IntValue, PointerValue};
use inkwell::AddressSpace;

/// What the thunk actually invokes. Plain function calls and
/// methods both route through `SpawnKind::Function` because the
/// receiver — when present — is already encoded as `args[0]` per
/// the method-call HIR contract; `spawn new Class(args)` needs an
/// allocate-then-ctor sequence that only `SpawnKind::Constructor`
/// carries enough information to emit.
enum SpawnKind<'ctx> {
    /// Direct call to a top-level user function or class method.
    /// Methods carry the receiver as `args[0]` so the thunk's
    /// pack/unpack walk handles them with no extra plumbing.
    Function(FunctionValue<'ctx>),
    /// `spawn new Class(args)` — allocate the class struct inside
    /// the thunk via `@malloc`, zero it, call `Class::__ctor(self, args…)`,
    /// then widen `self` (a pointer) to `i64` for the handle.
    Constructor {
        ctor: FunctionValue<'ctx>,
        struct_ty: StructType<'ctx>,
    },
}

pub(super) fn spawn_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let (kind, fut_ty, args_plan) = resolve_target(cg, inner)?;

    // Evaluate arguments at the spawn site (not inside the thunk) so
    // they observe the caller's stack frame and local values.
    let evaluated_args = lower_spawn_args(cg, args_plan.arg_exprs)?;

    // Pack into a heap struct (or use null when no args).
    let (args_ptr, args_struct_size) = pack_args(cg, &args_plan.arg_llvm_tys, &evaluated_args)?;

    let thunk = build_thunk(cg, kind, fut_ty, &args_plan, args_struct_size)?;

    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let spawn_fn_ty = i64_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
    let spawn_fn = cg.declare_runtime_fn(symbol::SPAWN_I64, spawn_fn_ty);

    let thunk_ptr = thunk.as_global_value().as_pointer_value();
    let site = cg.builder.build_call(
        spawn_fn,
        &[thunk_ptr.into(), args_ptr.into()],
        labels::LL_SPAWN_CALL,
    )?;
    cg.call_basic_value(site, "axle_spawn_i64 must return an i64")
}

pub(super) fn await_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fut: &HirExpr,
    _timeout: Option<&HirExpr>,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let handle = cg.lower_expr(fut)?;
    let handle_i64 = handle.into_int_value();

    let i64_ty = cg.context.i64_type();
    let await_fn_ty = i64_ty.fn_type(&[i64_ty.into()], false);
    let await_fn = cg.declare_runtime_fn(symbol::AWAIT_I64, await_fn_ty);

    let site = cg
        .builder
        .build_call(await_fn, &[handle_i64.into()], labels::LL_AWAIT_CALL)?;
    let raw_i64 = cg
        .call_basic_value(site, "axle_await_i64 must return an i64")?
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

/// Validate `inner` as a spawnable call and collect the target,
/// the outer (future-wrapped) HIR type, and the args plan.
///
/// Accepts three shapes:
///
///   1. `HirExprKind::Call` targeting a top-level function.
///   2. `HirExprKind::Call` targeting a method (audit W5.6) — the
///      receiver is `args[0]` per the method-call HIR contract,
///      so it's packed into the thunk's args struct alongside
///      the user-supplied parameters with no special handling.
///      Stdlib handle classes' methods fall back to `Unsupported`
///      because the receiver is an i32 registry handle and its
///      methods take that as first arg in a different ABI shape.
///   3. `HirExprKind::HeapAlloc` for `spawn new Class(args)`.
fn resolve_target<'a, 'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    inner: &'a HirExpr,
) -> Result<(SpawnKind<'ctx>, HirType, SpawnArgsPlan<'a, 'ctx>), CodegenError> {
    match &inner.kind {
        HirExprKind::Call(call) => {
            let target_fn = match call.target {
                HirCallTarget::Function(fid) => cg.resolve_function(fid)?,
                HirCallTarget::Method { class, method } => {
                    // Audit W5.6: stdlib handle classes use a
                    // distinct i32-handle ABI; their methods take
                    // the handle as `i32` first arg, not a pointer.
                    // The thunk's GEP unpack assumes pointer-typed
                    // receivers, so reject the handle classes
                    // explicitly with a pointed diagnostic.
                    if cg.hir.stdlib_handle_classes.contains(&class) {
                        return Err(unsupported(
                            "spawn on a stdlib handle-class method is not supported — \
                             call the method outside the spawn and pass the result",
                        ));
                    }
                    cg.resolve_method(class, method)?
                }
                HirCallTarget::Constructor(_)
                | HirCallTarget::Builtin(_)
                | HirCallTarget::Lambda(_)
                | HirCallTarget::Import(_) => {
                    return Err(unsupported(
                        "spawn supports top-level functions, methods, and \
                         `spawn new Class(args)` — this call shape is not handled",
                    ));
                }
            };
            let arg_llvm_tys = lower_arg_types(cg, &call.args)?;
            Ok((
                SpawnKind::Function(target_fn),
                inner.ty.clone(),
                SpawnArgsPlan {
                    arg_exprs: &call.args,
                    arg_llvm_tys,
                },
            ))
        }
        HirExprKind::HeapAlloc(alloc) => {
            if cg.hir.stdlib_handle_classes.contains(&alloc.ty) {
                return Err(unsupported(
                    "spawn on a stdlib handle class is not supported — \
                     construct it outside the spawn and pass the handle",
                ));
            }
            let struct_ty = cg
                .type_mapper
                .user_type(alloc.ty.0)
                .ok_or_else(|| internal_err(msg::struct_layout_missing(alloc.ty)))?;
            let &ctor_fid = cg.indices.constructors.get(&alloc.ty).ok_or_else(|| {
                unsupported(
                    "spawn on a class with no constructor is not supported — \
                     default-init isn't defined for concurrent construction",
                )
            })?;
            let ctor = cg.resolve_function(ctor_fid)?;
            let arg_llvm_tys = lower_arg_types(cg, &alloc.args)?;
            Ok((
                SpawnKind::Constructor { ctor, struct_ty },
                inner.ty.clone(),
                SpawnArgsPlan {
                    arg_exprs: &alloc.args,
                    arg_llvm_tys,
                },
            ))
        }
        _ => Err(unsupported(
            "spawn expression must be a direct function call or constructor — \
             closure capture not yet implemented",
        )),
    }
}

fn lower_arg_types<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Vec<inkwell::types::BasicTypeEnum<'ctx>>, CodegenError> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        out.push(cg.type_mapper.map(&a.ty)?);
    }
    Ok(out)
}

/// Eagerly evaluate each argument expression. Values are produced
/// in the caller's context and packed into the heap struct before
/// the thread is spawned.
fn lower_spawn_args<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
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
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arg_llvm_tys: &[inkwell::types::BasicTypeEnum<'ctx>],
    evaluated: &[BasicValueEnum<'ctx>],
) -> Result<(PointerValue<'ctx>, u64), CodegenError> {
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    if arg_llvm_tys.is_empty() {
        return Ok((ptr_ty.const_null(), 0));
    }

    let struct_ty = cg.context.struct_type(arg_llvm_tys, false);
    let size_const = struct_ty
        .size_of()
        .ok_or_else(|| internal_err("spawn args struct has no computable size"))?;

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
    let alloc_fn = cg.declare_runtime_fn(symbol::RAW_ALLOC, alloc_fn_ty);
    let alloc_site =
        cg.builder
            .build_call(alloc_fn, &[size_const.into()], labels::LL_SPAWN_ARGS_ALLOC)?;
    let ptr = cg
        .call_basic_value(alloc_site, "axle_raw_alloc must return a pointer")?
        .into_pointer_value();

    for (i, value) in evaluated.iter().enumerate() {
        let field_ptr =
            cg.builder
                .build_struct_gep(struct_ty, ptr, i as u32, &labels::ll_spawn_arg_ptr(i))?;
        cg.builder.build_store(field_ptr, *value)?;
    }

    Ok((ptr, size_guess.max(1)))
}

/// Emit a fresh `internal i64 (*mut u8)` function that unpacks the
/// args struct, executes the target (plain call or constructor
/// sequence), frees the struct, coerces the result to `i64`, and
/// returns.
fn build_thunk<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: SpawnKind<'ctx>,
    fut_ty: HirType,
    args_plan: &SpawnArgsPlan<'_, 'ctx>,
    args_struct_size: u64,
) -> Result<FunctionValue<'ctx>, CodegenError> {
    cg.thunk_counter += 1;
    let name = axle_common::abi::symbol::spawn_thunk_name(cg.thunk_counter);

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
        .ok_or_else(|| internal_err(msg::ARGV_PARAM_MISSING))?
        .into_pointer_value();

    // Unpack each argument from the heap struct.
    let unpacked = unpack_args(cg, args_ptr, &args_plan.arg_llvm_tys)?;

    let result: Option<BasicValueEnum<'ctx>> = match kind {
        SpawnKind::Function(target) => {
            let call_args: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
                unpacked.iter().copied().map(|v| v.into()).collect();
            let site = cg
                .builder
                .build_call(target, &call_args, labels::LL_SPAWN_BODY_CALL)?;
            site.try_as_basic_value().left()
        }
        SpawnKind::Constructor { ctor, struct_ty } => {
            Some(emit_ctor_alloc_call(cg, ctor, struct_ty, &unpacked)?.into())
        }
    };

    let widened = widen_value_to_i64(cg, result, &fut_ty)?;

    // Free the args struct before returning so spawn-with-args
    // doesn't leak. Zero-arg case was passed null — match that with
    // `size == 0`, which `axle_raw_free` treats as a no-op.
    let free_fn_ty = cg
        .context
        .void_type()
        .fn_type(&[ptr_ty.into(), i64_ty.into()], false);
    let free_fn = cg.declare_runtime_fn(symbol::RAW_FREE, free_fn_ty);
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

/// Load every arg from the packed heap struct. Empty arg lists skip
/// the struct dance entirely and return an empty vec.
fn unpack_args<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    args_ptr: PointerValue<'ctx>,
    arg_llvm_tys: &[inkwell::types::BasicTypeEnum<'ctx>],
) -> Result<Vec<BasicValueEnum<'ctx>>, CodegenError> {
    if arg_llvm_tys.is_empty() {
        return Ok(Vec::new());
    }
    let struct_ty = cg.context.struct_type(arg_llvm_tys, false);
    let mut out = Vec::with_capacity(arg_llvm_tys.len());
    for (i, field_ty) in arg_llvm_tys.iter().enumerate() {
        let field_ptr = cg.builder.build_struct_gep(
            struct_ty,
            args_ptr,
            i as u32,
            &labels::ll_thunk_arg_ptr(i),
        )?;
        let loaded = cg
            .builder
            .build_load(*field_ty, field_ptr, &labels::ll_thunk_arg(i))?;
        out.push(loaded);
    }
    Ok(out)
}

/// Emit the `malloc + memset + ctor(self, args…)` sequence inside a
/// spawn thunk and return the `self` pointer so the caller can widen
/// it to i64 for the task handle.
fn emit_ctor_alloc_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ctor: FunctionValue<'ctx>,
    struct_ty: StructType<'ctx>,
    unpacked_args: &[BasicValueEnum<'ctx>],
) -> Result<PointerValue<'ctx>, CodegenError> {
    let self_ptr = cg
        .builder
        .build_malloc(struct_ty.as_basic_type_enum(), labels::LL_HEAP_ALLOC)?;
    cg.builder.build_store(self_ptr, struct_ty.const_zero())?;
    let mut call_args: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
        Vec::with_capacity(unpacked_args.len() + 1);
    call_args.push(self_ptr.into());
    for v in unpacked_args {
        call_args.push((*v).into());
    }
    cg.builder
        .build_call(ctor, &call_args, labels::LL_CTOR_CALL)?;
    Ok(self_ptr)
}

/// Convert whatever the thunk produced (via a call or a ctor
/// sequence) into an `i64` suitable for the runtime's uniform
/// thread-handle ABI. `value == None` represents a `void`-returning
/// target.
fn widen_value_to_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: Option<BasicValueEnum<'ctx>>,
    fut_ty: &HirType,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();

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
        _ => Err(unsupported(msg::spawn_return_type_unsupported(fut_ty))),
    }
}

/// Inverse of [`widen_value_to_i64`]: convert the `i64` returned
/// by `axle_await_i64` into a value of `target_ty`.
fn narrow_i64_to_hir_type<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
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
        other => Err(unsupported(msg::await_cannot_produce(other))),
    }
}
