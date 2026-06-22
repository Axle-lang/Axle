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
//! cleanup (the `axle_raw_free` of the args struct emitted just
//! before the return below) is hand-written here precisely because
//! it can't piggy-back on the outer EmitState.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::concurrency::raw_alloc::alloc_raw_struct;
use crate::hir_codegen::concurrency::spawn::{SpawnArgsPlan, SpawnKind};
use crate::hir_codegen::concurrency::spawn_args_layout::SpawnArgsLayout;
use crate::hir_codegen::ctx::llvm_helpers;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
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
    let entry = cg.context.append_basic_block(thunk, labels::LL_ENTRY_BB);

    let saved = cg.mcg.builder.get_insert_block();
    cg.mcg.builder.position_at_end(entry);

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
                .mcg
                .builder
                .build_call(target, &call_args, labels::LL_SPAWN_BODY_CALL)?;
            llvm_helpers::call_site_basic(site)
        }
        SpawnKind::Constructor {
            ctor,
            struct_ty,
            class_id,
        } => Some(emit_ctor_alloc_call(cg, ctor, struct_ty, &unpacked, class_id)?.into()),
    };

    // For composite return types (Tuple / User struct / Array), the
    // normal path boxes the result via `axle_raw_alloc` so it fits in
    // an `i64`. But when an exception is in flight, the runtime
    // discards the return value (`return 0` in both `thread.rs` and
    // `coro/consume.rs`) before `unbox_composite_result` can run on
    // the consumer side — leaving the box permanently orphaned.
    //
    // Guard: poll `axle_has_exception()` *before* boxing. If an
    // exception is pending, skip the alloc entirely and return `i64 0`
    // immediately (consistent with what the runtime would have returned
    // anyway). The args-struct free still runs on the merge path so it
    // always completes before the thunk exits.
    //
    // Non-composite types never allocate a box, so no guard is needed
    // for them — `widen_value_to_i64` handles them without an alloc.
    let widened = if matches!(
        &result_ty,
        HirType::Tuple(_) | HirType::User(_) | HirType::Array { .. }
    ) {
        let bool_ty = cg.context.bool_type();
        let has_exc_fn_ty = bool_ty.fn_type(&[], false);
        let has_exc_fn = cg.declare_runtime_fn(symbol::HAS_EXCEPTION, has_exc_fn_ty)?;
        let has_exc_site = cg
            .mcg
            .builder
            .build_call(has_exc_fn, &[], labels::LL_THUNK_HAS_EXC)?;
        let has_exc = cg
            .call_basic_value(has_exc_site, "axle_has_exception must return an i1 (bool)")?
            .into_int_value();

        let box_bb = cg
            .context
            .append_basic_block(thunk, labels::LL_THUNK_COMPOSITE_BOX_BB);
        let throw_bb = cg
            .context
            .append_basic_block(thunk, labels::LL_THUNK_COMPOSITE_THROW_BB);
        let merge_bb = cg
            .context
            .append_basic_block(thunk, labels::LL_THUNK_COMPOSITE_MERGE_BB);

        // exception set → skip boxing, go to throw path
        cg.mcg
            .builder
            .build_conditional_branch(has_exc, throw_bb, box_bb)?;

        // box path: box the composite value, branch to merge
        cg.mcg.builder.position_at_end(box_bb);
        let composite_val = result.ok_or_else(|| internal_err(msg::SPAWN_RETURN_NO_SIZEOF))?;
        let boxed = box_composite_result(cg, composite_val, &result_ty)?;
        let box_end = cg
            .mcg
            .builder
            .get_insert_block()
            .ok_or_else(|| internal_err(msg::THUNK_COMPOSITE_NO_INSERT_BLOCK))?;
        cg.mcg.builder.build_unconditional_branch(merge_bb)?;

        // throw path: return i64 0 without allocating the box; the
        // runtime already returns 0 for an excepted task so this is
        // consistent with what the consumer side observes.
        cg.mcg.builder.position_at_end(throw_bb);
        let zero = i64_ty.const_zero();
        let throw_end = cg
            .mcg
            .builder
            .get_insert_block()
            .ok_or_else(|| internal_err(msg::THUNK_COMPOSITE_NO_INSERT_BLOCK))?;
        cg.mcg.builder.build_unconditional_branch(merge_bb)?;

        // merge: pick boxed pointer or 0 via phi
        cg.mcg.builder.position_at_end(merge_bb);
        let phi = cg
            .mcg
            .builder
            .build_phi(i64_ty, labels::LL_THUNK_COMPOSITE_PHI)?;
        phi.add_incoming(&[(&boxed, box_end), (&zero, throw_end)]);
        phi.as_basic_value().into_int_value()
    } else {
        widen_value_to_i64(cg, result, &result_ty)?
    };

    // Free the args struct before returning so spawn-with-args
    // doesn't leak. Zero-arg case was passed null — match that with
    // `size == 0`, which `axle_raw_free` treats as a no-op.
    let free_fn_ty = cg
        .context
        .void_type()
        .fn_type(&[ptr_ty.into(), i64_ty.into()], false);
    let free_fn = cg.declare_runtime_fn(symbol::SPAWN_ARGS_FREE, free_fn_ty)?;
    cg.mcg.builder.build_call(
        free_fn,
        &[args_ptr.into(), args_struct_size.into()],
        labels::LL_SPAWN_ARGS_FREE,
    )?;

    cg.mcg.builder.build_return(Some(&widened))?;

    if let Some(block) = saved {
        cg.mcg.builder.position_at_end(block);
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
    let layout = SpawnArgsLayout::from_arg_types(cg.context, arg_llvm_tys);
    if layout.is_empty() {
        return Ok(Vec::new());
    }
    let struct_ty = layout.struct_ty;
    let mut out = Vec::with_capacity(layout.field_tys.len());
    for (i, field_ty) in layout.field_tys.iter().enumerate() {
        let field_ptr = cg.mcg.builder.build_struct_gep(
            struct_ty,
            args_ptr,
            i as u32,
            &labels::ll_thunk_arg_ptr(i),
        )?;
        let loaded = cg
            .mcg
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
    class_id: axle_hir::TypeId,
) -> Result<PointerValue<'ctx>, CodegenError> {
    // Through the shared `malloc(i64)` choke point so the spawn thunk's
    // allocation shares the module-wide `malloc` signature rather than
    // inkwell's divergent (32-bit) `build_malloc` form.
    let self_ptr = cg.emit_struct_malloc(struct_ty)?;
    cg.mcg
        .builder
        .build_store(self_ptr, struct_ty.const_zero())?;
    let mut call_args: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
        Vec::with_capacity(unpacked_args.len() + 1);
    call_args.push(self_ptr.into());
    for v in unpacked_args {
        call_args.push((*v).into());
    }
    cg.mcg
        .builder
        .build_call(ctor, &call_args, labels::LL_CTOR_CALL)?;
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
/// `axle_raw_alloc(size_of(T))`, store the SSA value into it, and return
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
            .mcg
            .builder
            .build_int_z_extend(v, i64_ty, labels::LL_SPAWN_RET_ZEXT_I64)?),
        (Some(BasicValueEnum::IntValue(v)), HirType::I8 | HirType::I16 | HirType::I32) => Ok(cg
            .mcg
            .builder
            .build_int_s_extend(v, i64_ty, labels::LL_SPAWN_RET_SEXT_I64)?),
        (Some(BasicValueEnum::IntValue(v)), HirType::I64) => Ok(v),
        (Some(BasicValueEnum::FloatValue(v)), HirType::F32) => {
            let as_f64 = cg.mcg.builder.build_float_ext(
                v,
                cg.context.f64_type(),
                labels::LL_SPAWN_RET_F32_TO_F64,
            )?;
            Ok(cg
                .mcg
                .builder
                .build_bit_cast(as_f64, i64_ty, labels::LL_SPAWN_RET_F64_BITS)?
                .into_int_value())
        }
        (Some(BasicValueEnum::FloatValue(v)), HirType::F64) => Ok(cg
            .mcg
            .builder
            .build_bit_cast(v, i64_ty, labels::LL_SPAWN_RET_F64_BITS)?
            .into_int_value()),
        (Some(BasicValueEnum::PointerValue(v)), HirType::HeapOwned(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::HeapShared(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::HeapWeak(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::ArenaRef(..))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::Borrow(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::String) => Ok(cg
            .mcg
            .builder
            .build_ptr_to_int(v, i64_ty, labels::LL_SPAWN_RET_PTR_TO_I64)?),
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
        // Explicitly enumerate remaining `HirType` shapes so a new
        // variant fails to compile here rather than silently matching
        // this arm. Sema's async return-type gate (E0729) rejects any
        // non-portable handle type upstream, so an (value-kind, type)
        // mismatch reaching here is a sema ↔ thunk drift.
        (Some(_v), _other) => Err(internal_err(msg::spawn_widen_value_unmatched(
            std::any::type_name_of_val(&value),
            result_ty,
        ))),
    }
}

/// Allocate a result box of `size_of(target_ty)` via
/// `axle_raw_alloc`, store the composite SSA value into it, and
/// return the pointer widened to `i64`. The await-side
/// `narrow_i64_to_hir_type` pairs this with an `axle_raw_free`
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
    cg.mcg.builder.build_store(box_ptr, value)?;
    Ok(cg
        .mcg
        .builder
        .build_ptr_to_int(box_ptr, i64_ty, labels::LL_SPAWN_RET_PTR_TO_I64)?)
}
