//! `CoroCreate` lowering — the async call site.
//!
//! Calling an `async fn` runs nothing: allocate the coroutine frame
//! (`axle_spawn_args_alloc(sizeof %__AsyncFrame$f)`), stamp
//! `__state = ASYNC_STATE_START` into word 0, move the evaluated
//! arguments into the parameter fields (1..=N — the frame layout is
//! sema's contract, codegen transcribes the indices), and register
//! the resume function with `axle_coro_create`, which hands back the
//! `Future<T>` i64 handle.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::concurrency::raw_alloc::alloc_raw_struct;
use crate::hir_codegen::read;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_common::abi::{
    symbol, ASYNC_RESULT_DROP_NONE, ASYNC_RESULT_DROP_OWNED, ASYNC_RESULT_DROP_SHARED,
    ASYNC_RESULT_DROP_STRING, ASYNC_STATE_START,
};
use axle_hir::{HirCoroCreate, HirType};
use inkwell::values::{BasicValueEnum, PointerValue};
use inkwell::AddressSpace;

pub(in crate::hir_codegen) fn coro_create<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cc: &HirCoroCreate,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Evaluate every argument BEFORE allocating the frame. An argument
    // expression can itself throw — any `may_throw` call plants an unwind
    // branch — and a throw between the allocation and `axle_coro_create`
    // (which is where the runtime takes ownership) would leak the frame,
    // since it is never registered in the task table to be freed. Evaluating
    // first means such a throw unwinds with no frame yet allocated. This
    // mirrors `spawn.rs::lower_spawn_args`, which packs its args before
    // allocating for the same reason.
    let arg_values = cc
        .args
        .iter()
        .map(|arg| cg.lower_expr(arg))
        .collect::<Result<Vec<_>, CodegenError>>()?;
    build_coro_frame_and_register(cg, cc.resume, cc.frame_type, &arg_values)
}

/// Allocate + register a coroutine frame from **pre-evaluated** argument
/// values, returning the `Future<T>` i64 handle. Shared by two call sites:
/// the async call site ([`coro_create`], args = the HIR call args, evaluated
/// in the caller's frame) and the async-spawn thunk
/// ([`super::thunk`], args = the values unpacked from the spawn args struct
/// on the worker thread — `spawn asyncFn(...)`, thread-per-core). The caller
/// evaluates the args first: an arg that throws must unwind with no frame yet
/// allocated (the frame would leak, being unregistered — see [`coro_create`]).
pub(in crate::hir_codegen) fn build_coro_frame_and_register<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    resume: axle_hir::FunctionId,
    frame_type: axle_hir::TypeId,
    arg_values: &[BasicValueEnum<'ctx>],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let frame_st = cg.resolve_struct_type(frame_type)?;
    let size = frame_st
        .size_of()
        .ok_or_else(|| internal_err(msg::SPAWN_ARGS_NO_SIZE))?;

    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());

    // Frame allocation — same sized 8-aligned heap pair as the spawn
    // args struct; `axle_coro_await` frees it.
    let frame_ptr = alloc_raw_struct(cg, size, labels::LL_CORO_FRAME_ALLOC)?;

    // Word 0: __state = START. The pend / local fields are always
    // written before read by machine construction, so no memset.
    let state_gep = cg
        .ir()
        .struct_gep(frame_st, frame_ptr, 0, labels::LL_CORO_STATE_GEP)?;
    cg.ir()
        .store(state_gep, i64_ty.const_int(ASYNC_STATE_START as u64, false))?;

    // Null the owned-string fields so the frame teardown's free is a no-op
    // until the body assigns them — `frame_pool` recycles frames, so a
    // stale pointer here would be double-freed (and a cancel before the
    // assignment would free garbage). Field indices come from sema.
    let hir_fn = read::function::definition(cg, resume)
        .ok_or_else(|| internal_err(msg::CORO_CREATE_NOT_LOWERED))?;
    let owned_str_fields = hir_fn.async_owned_string_fields.clone();
    // Cloned (not borrowed) so `hir_fn`'s borrow of `cg.hir` ends here —
    // `result_drop_descriptor` below needs `cg` mutably (to resolve a class
    // destructor), which a still-live `&hir_fn.return_type` would conflict
    // with.
    let return_ty = hir_fn.return_type.clone();
    // A `Future<string>` (or `Future<Shared<T>>` / plain-class `Future<T>`)
    // coroutine's *result* — the `i64` its resume fn returns on completion —
    // is never touched by the in-body `drop_insertion` cleanup (that
    // machinery only ever sees the *frame*, not the boxed return value
    // handed to the runtime); its sole release paths are a normal `await`
    // (ownership transfers to the caller) or `axle_future_cancel` discarding
    // it. The async fn's logical element type (`return_type`, kept distinct
    // from the `i64` resume ABI in `effective_return_type`) is the stamped
    // source of truth `result_drop_descriptor` classifies; `peel_nullable`
    // strips a `T | null` layer so a resolved-non-null result under a
    // `Future<T | null>` signature is still released on `cancel` — the
    // runtime's release primitives are all null-safe, so a resolved-null
    // result releases harmlessly instead of leaking.
    let (result_kind, result_dtor_ptr) = result_drop_descriptor(cg, &return_ty, ptr_ty)?;
    let null_ptr = ptr_ty.const_null();
    for &idx in &owned_str_fields {
        let gep = cg
            .ir()
            .struct_gep(frame_st, frame_ptr, idx, &labels::ll_field_gep(idx))?;
        cg.ir().store(gep, null_ptr)?;
    }

    // Move the pre-evaluated args into the parameter fields (1..=N). The
    // frame layout is sema's contract; codegen transcribes the indices.
    for (i, value) in arg_values.iter().enumerate() {
        let idx = (i + 1) as u32;
        let gep = cg
            .ir()
            .struct_gep(frame_st, frame_ptr, idx, &labels::ll_field_gep(idx))?;
        cg.ir().store(gep, *value)?;
    }

    // Owned-string field-offset descriptor: a static `[i64 x N]` of byte
    // offsets the runtime walks to free those fields on every frame
    // teardown (completion / exception / cancel) — see
    // `axle_coro_create`. One global per frame type (deduped by name).
    let (offsets_ptr, offsets_len) =
        owned_string_offsets_global(cg, frame_st, resume, &owned_str_fields)?;

    // Register the machine:
    // axle_coro_create(resume, frame, size, owned_str_offsets, n,
    //                   result_kind, result_dtor).
    let resume_fn = cg
        .mcg
        .functions
        .get(resume.0 as usize)
        .copied()
        .ok_or_else(|| internal_err(msg::CORO_CREATE_NOT_LOWERED))?;
    let create_ty = i64_ty.fn_type(
        &[
            ptr_ty.into(),
            ptr_ty.into(),
            i64_ty.into(),
            ptr_ty.into(),
            i64_ty.into(),
            i64_ty.into(),
            ptr_ty.into(),
        ],
        false,
    );
    let create_fn = cg.declare_runtime_fn(symbol::CORO_CREATE, create_ty)?;
    let resume_ptr = resume_fn.as_global_value().as_pointer_value();
    let call = cg.ir().call(
        create_fn,
        &[
            resume_ptr.into(),
            frame_ptr.into(),
            size.into(),
            offsets_ptr.into(),
            offsets_len.into(),
            i64_ty.const_int(result_kind as u64, false).into(),
            result_dtor_ptr.into(),
        ],
        labels::LL_CORO_CREATE_CALL,
    )?;
    cg.call_basic_value(call, "axle_coro_create must return an i64")
}

/// Classify the async fn's **result** teardown (see the call-site comment
/// above) into the `(result_kind, result_dtor)` pair `axle_coro_create`
/// passes to the runtime: the discriminant `axle_future_cancel` switches on
/// (`ASYNC_RESULT_DROP_*`), plus the class destructor's `FunctionValue`
/// pointer for the `SHARED` / `OWNED` kinds — `ptr_ty.const_null()` when the
/// class has none (or the kind doesn't use one). Reads the class id straight
/// off the type (`peel_class_id`) and the destructor off
/// `cg.indices.destructors` — the same registry `stmt/cleanup.rs`'s
/// `lower_stack_dtor` and `alloc/refcount`'s `emit_refcount_dec_with_drop`
/// already consult for the identical "does this class have a dtor" question,
/// so this classification cannot disagree with the normal scope-exit
/// teardown of the same shape.
///
/// Only `String` / `Shared<T>` / `HeapOwned<T>` are covered — an array or
/// other composite `Future<T>` result classifies as `ASYNC_RESULT_DROP_NONE`
/// (a leak on cancel, never a double-free) until it gets the same treatment.
fn result_drop_descriptor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    return_ty: &HirType,
    ptr_ty: inkwell::types::PointerType<'ctx>,
) -> Result<(i64, PointerValue<'ctx>), CodegenError> {
    let peeled = return_ty.peel_nullable();
    let (kind, class_id) = match peeled {
        HirType::String => (ASYNC_RESULT_DROP_STRING, None),
        HirType::HeapShared(_) => (ASYNC_RESULT_DROP_SHARED, peeled.peel_class_id()),
        HirType::HeapOwned(_) => (ASYNC_RESULT_DROP_OWNED, peeled.peel_class_id()),
        _ => (ASYNC_RESULT_DROP_NONE, None),
    };
    let dtor_ptr = match class_id.and_then(|cid| cg.indices.destructors.get(&cid).copied()) {
        Some(dtor_fid) => cg
            .resolve_function(dtor_fid)?
            .as_global_value()
            .as_pointer_value(),
        None => ptr_ty.const_null(),
    };
    Ok((kind, dtor_ptr))
}

/// Materialise (or reuse) the static `[i64 x N]` of byte offsets of the
/// frame's owned-string fields, returning `(ptr-to-array, N)`. Empty list →
/// `(null, 0)`. One global per frame type, keyed by the resume function id.
fn owned_string_offsets_global<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    frame_st: inkwell::types::StructType<'ctx>,
    resume: axle_hir::FunctionId,
    field_indices: &[u32],
) -> Result<
    (
        inkwell::values::PointerValue<'ctx>,
        inkwell::values::IntValue<'ctx>,
    ),
    CodegenError,
> {
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    if field_indices.is_empty() {
        return Ok((ptr_ty.const_null(), i64_ty.const_zero()));
    }
    let name = labels::ll_frame_owned_str_offsets(resume.0);
    let global = match cg.mcg.module.get_global(&name) {
        Some(g) => g,
        None => {
            let layout = cg.abi_layout();
            let offsets: Vec<inkwell::values::IntValue<'ctx>> = field_indices
                .iter()
                .map(|&idx| {
                    // A `None` offset means `idx` is out of range for the frame
                    // — offset 0 (the `__state` word) would be catastrophic, so
                    // fail loudly instead of substituting it.
                    let off = layout
                        .offset_of_element(&frame_st, idx)
                        .ok_or_else(|| internal_err(msg::CORO_OWNED_STR_FIELD_OUT_OF_RANGE))?;
                    Ok(i64_ty.const_int(off, false))
                })
                .collect::<Result<Vec<_>, CodegenError>>()?;
            let init = i64_ty.const_array(&offsets);
            let g = cg.mcg.module.add_global(init.get_type(), None, &name);
            g.set_initializer(&init);
            g.set_constant(true);
            g.set_linkage(inkwell::module::Linkage::Internal);
            g
        }
    };
    Ok((
        global.as_pointer_value(),
        i64_ty.const_int(field_indices.len() as u64, false),
    ))
}
