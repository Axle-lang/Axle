//! The internal `i64 (*mut u8)` thunk that runs on the spawned
//! thread — unpacks args from the heap struct, dispatches to the
//! target (free function or `new Class(...)` ctor sequence), frees
//! the struct, and widens the result to `i64` for the uniform
//! handle ABI.
//!
//! **Why this bypasses `ModuleCg::declare_function`** — spawn thunks
//! are addressed only by `FunctionValue`, never by a HIR
//! `FunctionId`. They live in the LLVM module under a synthesised
//! `__axle_spawn_thunk_<n>` symbol and are captured into the spawn
//! call site at the moment they're built. Going through
//! [`ModuleCg::declare_function`] would push them into
//! `mcg.functions` and shift the `FunctionId.0` index that pass 3
//! relies on. The freeze invariant on `mcg.functions` protects the
//! HIR-level user index; thunks deliberately stay outside it.
//!
//! **Why `build_return` here is not routed through
//! `emit_function_exit`** — `EmitState` (defer / cleanup / arena
//! stacks) belongs to the *outer* function that contains the
//! `spawn` expression, not to the thunk body. Routing the thunk's
//! terminator through the canonical exit chain would emit the
//! outer function's defers and synchronized cleanups inside the
//! thunk, which runs on a separate thread with no relationship to
//! that state. The thunk owns no defers, no try-scope, no arena —
//! a bare `build_return` is the right shape, and the thunk's own
//! cleanup (the `axle_spawn_args_free` of the args struct emitted just
//! before the return below) is hand-written here precisely because
//! it can't piggy-back on the outer EmitState.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::concurrency::raw_alloc::alloc_raw_struct;
use crate::hir_codegen::concurrency::spawn::{SpawnArgsPlan, SpawnKind};
use crate::hir_codegen::concurrency::spawn_args_layout::SpawnArgsLayout;
use crate::hir_codegen::ctx::llvm_helpers;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr, Diamond};
use axle_common::abi::symbol;
use axle_hir::HirType;
use inkwell::module::Linkage;
use inkwell::types::{BasicType, StructType};
use inkwell::values::{BasicValueEnum, FunctionValue, IntValue, PointerValue};
use inkwell::AddressSpace;

/// Emit a fresh `internal i64 (*mut u8)` function that unpacks the
/// args struct, executes the target (plain call or constructor
/// sequence), frees the struct, coerces the result to `i64`, and
/// returns.
pub(super) fn build_thunk<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: SpawnKind<'ctx>,
    result_ty: HirType,
    args_plan: &SpawnArgsPlan<'_, 'ctx>,
    args_struct_size: IntValue<'ctx>,
) -> Result<FunctionValue<'ctx>, CodegenError> {
    cg.mcg.thunk_counter += 1;
    let name = symbol::spawn_thunk_name(cg.mcg.thunk_counter);

    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let thunk_ty = i64_ty.fn_type(&[ptr_ty.into()], false);
    let thunk = cg
        .mcg
        .module
        .add_function(&name, thunk_ty, Some(Linkage::Internal));
    let entry = cg.ir().append_in(thunk, labels::LL_ENTRY_BB);

    let saved = cg.ir().insert_block();
    cg.ir().position(entry);

    let args_ptr = expect_ptr(
        thunk
            .get_nth_param(0)
            .ok_or_else(|| internal_err(msg::ARGV_PARAM_MISSING))?,
        "spawn thunk args-struct param is a pointer",
    )?;

    // Unpack each argument from the heap struct.
    let unpacked = unpack_args(cg, args_ptr, &args_plan.arg_llvm_tys)?;

    let widened: IntValue<'ctx> = match kind {
        SpawnKind::AsyncCoroutine { resume, frame_type } => {
            // Build + register the coroutine frame on THIS worker thread (its
            // own thread-local task table + reactor are lazily created here),
            // then drive it to completion. `axle_coro_await` returns the
            // coroutine's already-widened `i64` result — the same widen/narrow
            // SSOT a `Task<T>` uses — so the `.join()` narrow with the same `T`
            // round-trips; no `widen_value_to_i64` here. The coroutine *frame*
            // is a separate allocation `axle_coro_await` frees; the args-struct
            // shell is freed by the common tail below (its owned-string
            // contents moved into the frame).
            let fut = super::coro_create::build_coro_frame_and_register(
                cg, resume, frame_type, &unpacked,
            )?;
            let fut_handle = expect_int(fut, "axle_coro_create returns an i64 Future handle")?;
            let await_ty = i64_ty.fn_type(&[i64_ty.into()], false);
            let await_fn = cg.declare_runtime_fn(symbol::CORO_AWAIT, await_ty)?;
            let site =
                cg.ir()
                    .call(await_fn, &[fut_handle.into()], labels::LL_SPAWN_ASYNC_AWAIT)?;
            expect_int(
                cg.call_basic_value(site, "axle_coro_await must return an i64")?,
                "axle_coro_await returns an i64",
            )?
        }
        SpawnKind::Function(target) => {
            let call_args: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
                unpacked.iter().copied().map(|v| v.into()).collect();
            let site = cg
                .ir()
                .call(target, &call_args, labels::LL_SPAWN_BODY_CALL)?;
            let result = llvm_helpers::call_site_basic(site);
            widen_call_result(cg, thunk, result, &result_ty)?
        }
        SpawnKind::Constructor {
            ctor,
            struct_ty,
            class_id,
        } => {
            let result =
                Some(emit_ctor_alloc_call(cg, ctor, struct_ty, &unpacked, class_id)?.into());
            widen_call_result(cg, thunk, result, &result_ty)?
        }
    };

    // Free the args struct before returning so spawn-with-args
    // doesn't leak. Zero-arg case was passed null — match that with
    // `size == 0`, which `axle_spawn_args_free` treats as a no-op.
    let free_fn_ty = cg
        .context
        .void_type()
        .fn_type(&[ptr_ty.into(), i64_ty.into()], false);
    let free_fn = cg.declare_runtime_fn(symbol::SPAWN_ARGS_FREE, free_fn_ty)?;
    cg.ir().call(
        free_fn,
        &[args_ptr.into(), args_struct_size.into()],
        labels::LL_SPAWN_ARGS_FREE,
    )?;

    cg.ir().ret(Some(&widened))?;

    if let Some(block) = saved {
        cg.ir().position(block);
    }
    Ok(thunk)
}

/// Coerce a plain-call / ctor thunk `result` into the `i64` handle value. A
/// composite (`Tuple` / `User` struct / `Array`) is boxed via
/// `axle_spawn_args_alloc` so it fits in an `i64` — guarded by an in-flight
/// exception poll: when a throw is pending the runtime discards the return
/// value (`return 0` in both `thread.rs` and `coro/consume.rs`) before the
/// consumer can unbox it, so boxing would orphan the allocation; the guard
/// returns `i64 0` on that path instead (the args-struct free still runs on
/// the merge path). A scalar / pointer goes straight through
/// [`widen_value_to_i64`], which needs no box. (`SpawnKind::AsyncCoroutine`
/// skips this entirely — `axle_coro_await` already returns the widened i64.)
fn widen_call_result<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    thunk: FunctionValue<'ctx>,
    result: Option<BasicValueEnum<'ctx>>,
    result_ty: &HirType,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    if !matches!(
        result_ty,
        HirType::Tuple(_) | HirType::User(_) | HirType::Array { .. }
    ) {
        return widen_value_to_i64(cg, result, result_ty);
    }
    let bool_ty = cg.context.bool_type();
    let has_exc_fn_ty = bool_ty.fn_type(&[], false);
    let has_exc_fn = cg.declare_runtime_fn(symbol::HAS_EXCEPTION, has_exc_fn_ty)?;
    let has_exc_site = cg.ir().call(has_exc_fn, &[], labels::LL_THUNK_HAS_EXC)?;
    let has_exc = expect_int(
        cg.call_basic_value(has_exc_site, "axle_has_exception must return an i1 (bool)")?,
        "axle_has_exception returns an i1",
    )?;

    let box_bb = cg.ir().append_in(thunk, labels::LL_THUNK_COMPOSITE_BOX_BB);
    let throw_bb = cg
        .ir()
        .append_in(thunk, labels::LL_THUNK_COMPOSITE_THROW_BB);
    let merge_bb = cg
        .ir()
        .append_in(thunk, labels::LL_THUNK_COMPOSITE_MERGE_BB);

    // exception set → skip boxing, go to throw path
    cg.ir().cond_br(has_exc, throw_bb, box_bb)?;

    // box path: box the composite value, branch to merge
    cg.ir().position(box_bb);
    let composite_val = result.ok_or_else(|| internal_err(msg::SPAWN_COMPOSITE_RESULT_NONE))?;
    let boxed = box_composite_result(cg, composite_val, result_ty)?;
    let box_end = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::THUNK_COMPOSITE_NO_INSERT_BLOCK))?;
    cg.ir().br(merge_bb)?;

    // throw path: return i64 0 without allocating the box.
    cg.ir().position(throw_bb);
    let zero = i64_ty.const_zero();
    let throw_end = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::THUNK_COMPOSITE_NO_INSERT_BLOCK))?;
    cg.ir().br(merge_bb)?;

    // merge: pick boxed pointer or 0 via phi
    cg.ir().position(merge_bb);
    // Both arms end in an unconditional `br merge_bb`, so the diamond is the
    // two-live shape: the boxed pointer against the throw path's `0`.
    let joined = Diamond::seal(
        &cg.ir(),
        i64_ty.into(),
        (Some(boxed.into()), Some(box_end)),
        (Some(zero.into()), Some(throw_end)),
        labels::LL_THUNK_COMPOSITE_PHI,
    )?;
    Ok(expect_int(
        joined,
        "spawn thunk composite-return phi is i64",
    )?)
}

/// Load every arg from the packed heap struct. Empty arg lists skip
/// the struct dance entirely and return an empty vec.
fn unpack_args<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    args_ptr: PointerValue<'ctx>,
    arg_llvm_tys: &[inkwell::types::BasicTypeEnum<'ctx>],
) -> Result<Vec<BasicValueEnum<'ctx>>, CodegenError> {
    let layout = SpawnArgsLayout::from_arg_types(cg.context, arg_llvm_tys);
    if layout.is_empty() {
        return Ok(Vec::new());
    }
    let struct_ty = layout.struct_ty;
    let mut out = Vec::with_capacity(layout.field_tys.len());
    for (i, field_ty) in layout.field_tys.iter().enumerate() {
        let field_ptr =
            cg.ir()
                .struct_gep(struct_ty, args_ptr, i as u32, &labels::ll_thunk_arg_ptr(i))?;
        let loaded = cg
            .ir()
            .load(*field_ty, field_ptr, &labels::ll_thunk_arg(i))?;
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
    class_id: axle_hir::TypeId,
) -> Result<PointerValue<'ctx>, CodegenError> {
    // Through the shared `malloc(i64)` choke point so the spawn thunk's
    // allocation shares the module-wide `malloc` signature rather than
    // inkwell's divergent (32-bit) `build_malloc` form.
    let self_ptr = cg.emit_struct_malloc(struct_ty)?;
    cg.ir().store(self_ptr, struct_ty.const_zero())?;
    let mut call_args: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
        Vec::with_capacity(unpacked_args.len() + 1);
    call_args.push(self_ptr.into());
    for v in unpacked_args {
        call_args.push((*v).into());
    }
    cg.ir().call(ctor, &call_args, labels::LL_CTOR_CALL)?;
    // Stamp the most-derived id into the leading RTTI slot via
    // `cg.stamp_tag`. Unlike the guarded `new` path (which silently skips
    // a non-class), `class_id` here is always a `SpawnKind::Constructor`
    // class, so a miss means sema and codegen drifted — surface it as
    // `internal_err` so CI sees a diagnostic instead of an unstamped tag
    // (later wrong-class RTTI dispatch / UB).
    if cg.class_def(class_id).is_none() {
        return Err(internal_err(msg::SPAWN_CTOR_CLASS_LOOKUP_MISS));
    }
    cg.stamp_tag(struct_ty, self_ptr, class_id)?;
    Ok(self_ptr)
}

/// Convert whatever the thunk produced (via a call or a ctor sequence)
/// into an `i64` suitable for the runtime's uniform handle ABI.
/// `result_ty` is the unwrapped inner type `T` (already peeled from
/// `Task<T>` / `Future<T>` at the call site in `spawn_expr`).
/// `value == None` represents a `void`-returning target.
///
/// Composite returns (`Tuple` / `User` struct / `Array<Static>`) don't fit
/// in an `i64`, so they get **boxed**: allocate a heap struct via
/// `axle_spawn_args_alloc(size_of(T))`, store the SSA value into it, and return
/// the pointer widened to `i64`. The matching
/// [`super::await_op::narrow_i64_to_hir_type`] does the inverse — inttoptr,
/// load, free — so the user-visible memory model is "the box exists exactly
/// long enough for the await to copy out". This must stay symmetric with
/// `narrow_i64_to_hir_type`: every type one handles, the other must too.
pub(in crate::hir_codegen) fn widen_value_to_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: Option<BasicValueEnum<'ctx>>,
    result_ty: &HirType,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();

    match (value, result_ty) {
        (None, _) | (_, HirType::Unit) => Ok(i64_ty.const_zero()),
        // `bool` (`i1`) and `char` (`i32` Unicode codepoint, always
        // ≥ 0) widen by zero-extension — both are unsigned values, so
        // a sign-extend would be wrong. The narrow side truncates back.
        (Some(BasicValueEnum::IntValue(v)), HirType::Bool | HirType::Char) => Ok(cg
            .ir()
            .int_z_extend(v, i64_ty, labels::LL_SPAWN_RET_ZEXT_I64)?),
        (Some(BasicValueEnum::IntValue(v)), HirType::I8 | HirType::I16 | HirType::I32) => Ok(cg
            .ir()
            .int_s_extend(v, i64_ty, labels::LL_SPAWN_RET_SEXT_I64)?),
        (Some(BasicValueEnum::IntValue(v)), HirType::I64) => Ok(v),
        (Some(BasicValueEnum::FloatValue(v)), HirType::F32) => {
            let as_f64 =
                cg.ir()
                    .float_ext(v, cg.context.f64_type(), labels::LL_SPAWN_RET_F32_TO_F64)?;
            Ok(expect_int(
                cg.ir()
                    .bit_cast(as_f64, i64_ty, labels::LL_SPAWN_RET_F64_BITS)?,
                "spawn F32 return f64-bit pattern is i64",
            )?)
        }
        (Some(BasicValueEnum::FloatValue(v)), HirType::F64) => Ok(expect_int(
            cg.ir().bit_cast(v, i64_ty, labels::LL_SPAWN_RET_F64_BITS)?,
            "spawn F64 return f64-bit pattern is i64",
        )?),
        (Some(BasicValueEnum::PointerValue(v)), HirType::HeapOwned(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::HeapShared(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::HeapWeak(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::ArenaRef(..))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::Borrow(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::String) => {
            Ok(cg
                .ir()
                .ptr_to_int(v, i64_ty, labels::LL_SPAWN_RET_PTR_TO_I64)?)
        }
        // A stdlib handle class value is already the i64 registry
        // handle.
        (Some(BasicValueEnum::IntValue(v)), HirType::User(id))
            if cg.hir.stdlib_handle_classes.contains(id) =>
        {
            Ok(v)
        }
        // Composite returns (Tuple / User-struct / Array) — box on
        // the heap, return the pointer widened to i64. The await
        // side unboxes + frees.
        (Some(v), HirType::Tuple(_) | HirType::User(_) | HirType::Array { .. }) => {
            box_composite_result(cg, v, result_ty)
        }
        // Catch-all for any `(value kind, HirType)` pair the arms above
        // don't handle. The pair space is open, so this is a wildcard
        // that surfaces a typed internal error rather than a
        // compile-forced enumeration. Sema's async return-type gate
        // (E0729) rejects any non-portable handle type upstream, so a
        // mismatch reaching here is a sema ↔ thunk drift, not a
        // user-facing feature gap.
        (Some(_v), _other) => Err(internal_err(msg::spawn_widen_value_unmatched(
            std::any::type_name_of_val(&value),
            result_ty,
        ))),
    }
}

/// Allocate a result box of `size_of(target_ty)` via
/// `axle_spawn_args_alloc`, store the composite SSA value into it, and
/// return the pointer widened to `i64`. The await-side
/// `narrow_i64_to_hir_type` pairs this with an `axle_spawn_args_free`
/// using the same size so the freelist stays balanced.
fn box_composite_result<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: BasicValueEnum<'ctx>,
    target_ty: &HirType,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let llvm_ty = cg.mcg.type_mapper.map(target_ty)?;
    let size_const = llvm_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::SPAWN_RETURN_NO_SIZEOF))?;
    let box_ptr = alloc_raw_struct(cg, size_const, labels::LL_SPAWN_RET_BOX_ALLOC)?;
    cg.ir().store(box_ptr, value)?;
    Ok(cg
        .ir()
        .ptr_to_int(box_ptr, i64_ty, labels::LL_SPAWN_RET_PTR_TO_I64)?)
}
