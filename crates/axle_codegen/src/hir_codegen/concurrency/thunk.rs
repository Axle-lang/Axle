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

use super::spawn::{SpawnArgsPlan, SpawnKind};
use super::spawn_args_layout::SpawnArgsLayout;
use crate::error::{internal_err, msg, CodegenError};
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
    fut_ty: HirType,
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

    let widened = widen_value_to_i64(cg, result, &fut_ty)?;

    // Free the args struct before returning so spawn-with-args
    // doesn't leak. Zero-arg case was passed null — match that with
    // `size == 0`, which `axle_raw_free` treats as a no-op.
    let free_fn_ty = cg
        .context
        .void_type()
        .fn_type(&[ptr_ty.into(), i64_ty.into()], false);
    let free_fn = cg.declare_runtime_fn(symbol::SPAWN_ARGS_FREE, free_fn_ty);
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
    // Stamp the RTTI tag at the trailing `__type_id` slot (same
    // contract as `allocation::stamp_type_id` for non-spawn paths). A
    // class-lookup miss means sema and codegen drifted on what
    // `class_id` refers to — silent skip would leave the spawned
    // object with an unstamped tag and a runtime RTTI dispatch on it
    // would return the wrong class. Surface it as `internal_err` so
    // CI sees a diagnostic instead of a downstream UB.
    let fields = match cg.class_def(class_id) {
        Some(axle_hir::HirTypeDef::Class { fields, .. }) => fields,
        _ => return Err(internal_err(msg::SPAWN_CTOR_CLASS_LOOKUP_MISS)),
    };
    let tag_ptr = cg.mcg.builder.build_struct_gep(
        struct_ty,
        self_ptr,
        fields.len() as u32,
        labels::LL_RTTI_TAG_PTR,
    )?;
    let i32_ty = cg.context.i32_type();
    cg.mcg
        .builder
        .build_store(tag_ptr, i32_ty.const_int(class_id.0 as u64, false))?;
    Ok(self_ptr)
}

/// Convert whatever the thunk produced (via a call or a ctor
/// sequence) into an `i64` suitable for the runtime's uniform
/// thread-handle ABI. `value == None` represents a `void`-returning
/// target.
///
/// Composite returns (`Tuple` / `User` struct / `Array<Static>`)
/// don't fit in an `i64`, so they get **boxed**: allocate a heap
/// struct via `axle_raw_alloc(size_of(T))`, store the SSA value
/// into it, and return the pointer widened to `i64`. The matching
/// [`super::await_op::narrow_i64_to_hir_type`] does the inverse —
/// inttoptr, load, free — so the user-visible memory model is "the
/// box exists exactly long enough for the await to copy out".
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
                    .mcg
                    .builder
                    .build_int_z_extend(v, i64_ty, labels::LL_SPAWN_RET_ZEXT_I64)?)
            }
        }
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
        | (Some(BasicValueEnum::PointerValue(v)), HirType::ArenaRef(..))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::Borrow(_))
        | (Some(BasicValueEnum::PointerValue(v)), HirType::String) => Ok(cg
            .mcg
            .builder
            .build_ptr_to_int(v, i64_ty, labels::LL_SPAWN_RET_PTR_TO_I64)?),
        // Composite returns (Tuple / User-struct / Array) — box on
        // the heap, return the pointer widened to i64. The await
        // side unboxes + frees.
        (Some(v), HirType::Tuple(_) | HirType::User(_) | HirType::Array { .. }) => {
            box_composite_result(cg, v, t)
        }
        // Explicitly enumerate the remaining `HirType` shapes so a
        // future variant fails to compile here rather than silently
        // matching this generic Unsupported arm.
        // Each case routes to the same `spawn_return_type_unsupported`
        // diagnostic the user sees, but the internal
        // `spawn_widen_value_unmatched` template is reachable via
        // `internal_err` if a (value-kind, fut-ty) drift between
        // sema and the thunk lowering ever surfaces here.
        (Some(v), other) => {
            let _ = (v, other);
            Err(internal_err(msg::spawn_widen_value_unmatched(
                std::any::type_name_of_val(&value),
                fut_ty,
            )))
        }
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
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let llvm_ty = cg.mcg.type_mapper.map(target_ty)?;
    let size_const = llvm_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::SPAWN_RETURN_NO_SIZEOF))?;
    let alloc_fn_ty = ptr_ty.fn_type(&[i64_ty.into()], false);
    let alloc_fn = cg.declare_runtime_fn(symbol::SPAWN_ARGS_ALLOC, alloc_fn_ty);
    let alloc_site = cg.mcg.builder.build_call(
        alloc_fn,
        &[size_const.into()],
        labels::LL_SPAWN_RET_BOX_ALLOC,
    )?;
    let box_ptr = cg
        .call_basic_value(alloc_site, "axle_raw_alloc must return a pointer")?
        .into_pointer_value();
    cg.mcg.builder.build_store(box_ptr, value)?;
    Ok(cg
        .mcg
        .builder
        .build_ptr_to_int(box_ptr, i64_ty, labels::LL_SPAWN_RET_PTR_TO_I64)?)
}
