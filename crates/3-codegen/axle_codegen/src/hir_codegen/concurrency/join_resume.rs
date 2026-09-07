//! `JoinCreate`'s resume-function synthesis — the state-machine half of the
//! join lowering (`join_create.rs` owns the entry lowering + frame build).
//!
//! [`build_join_resume`] emits the `internal i64 (*mut u8)` join-resume
//! function `join_create` registers via `axle_coro_create`. It is a
//! **suspending** machine, not a blocking drive: driving every child inline
//! from within a resume deadlocks against the enclosing resume batch (see
//! `axle_runtime::coro::join`). Its body:
//! 1. reads its frame's join-state pointer. Null ⇒ first entry: call
//!    `axle_join_begin(children, count)` and store the returned collector;
//!    non-null ⇒ a resume that continues where the last one parked.
//! 2. calls `axle_join_step(collector)` — one non-driving pass over the
//!    not-yet-collected children. On `JOIN_STEP_PENDING` the join parked on a
//!    child (the step recorded it), so return 0 with the frame state left at
//!    `ASYNC_STATE_START`: the scheduler sees a non-`DONE` state and suspends
//!    the machine, and settling that child re-queues it for the next step.
//! 3. on `JOIN_STEP_THREW`, reclaim the collector (which re-stashes the
//!    first-by-order exception), free the children buffer, store
//!    `ASYNC_STATE_DONE` and return 0 — the scheduler's post-resume check
//!    captures the pending exception into this handle's `Done { exception }`.
//! 4. on `JOIN_STEP_DONE`, take the raw `i64[count]` buffer, narrow each
//!    element to the stamped type `T` (only codegen knows `T` — CONV-001),
//!    rebuild a genuine `T[]`, free both scratch buffers and the collector,
//!    box the array pointer through the ordinary coroutine `Array` result
//!    convention (`thunk::widen_value_to_i64`), store `ASYNC_STATE_DONE` and
//!    return it.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::tier_resolver::emit_buffer_free;
use crate::hir_codegen::array_storage::widen_to_storage;
use crate::hir_codegen::concurrency::await_op::narrow_i64_to_hir_type;
use crate::hir_codegen::concurrency::thunk::widen_value_to_i64;
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::mem::{dynamic_array_alloc_base, malloc_array_core};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr, ElemGep};
use axle_common::abi::{symbol, ASYNC_STATE_DONE, JOIN_STEP_PENDING, JOIN_STEP_THREW};
use axle_hir::{ArraySize, HirAllocStrategy, HirType};
use inkwell::module::Linkage;
use inkwell::values::{FunctionValue, PointerValue};
use inkwell::AddressSpace;
use inkwell::IntPredicate;

use super::join_create::join_frame_type;

/// Synthesise the `internal i64 (*mut u8)` join-resume state machine for this
/// call site. Mirrors `thunk::build_thunk`'s add-function / append / position
/// dance: builds a wholly separate function, then restores the caller's
/// builder position so the outer lowering resumes undisturbed.
pub(super) fn build_join_resume<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem_result: &HirType,
) -> Result<FunctionValue<'ctx>, CodegenError> {
    cg.mcg.thunk_counter += 1;
    let name = symbol::join_resume_name(cg.mcg.thunk_counter);
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let frame_ty = join_frame_type(cg);
    let fn_ty = i64_ty.fn_type(&[ptr_ty.into()], false);
    let resume = cg
        .mcg
        .module
        .add_function(&name, fn_ty, Some(Linkage::Internal));

    let saved = cg.ir().insert_block();
    let entry = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_ENTRY);
    cg.ir().position(entry);

    let frame_ptr = expect_ptr(
        resume
            .get_nth_param(0)
            .ok_or_else(|| internal_err(msg::JOIN_RESUME_FRAME_PARAM_MISSING))?,
        "join-resume frame param is a pointer",
    )?;

    // Branch on whether the collector already exists: null ⇒ first entry.
    let js_gep = cg
        .ir()
        .struct_gep(frame_ty, frame_ptr, 3, labels::LL_JOIN_RESUME_JS_LOAD)?;
    let js0 = expect_ptr(
        cg.ir()
            .load(ptr_ty, js_gep, labels::LL_JOIN_RESUME_JS_LOAD)?,
        "join frame join-state field is a pointer",
    )?;
    let is_null = cg.ir().is_null(js0, labels::LL_JOIN_RESUME_JS_IS_NULL)?;
    let begin_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_BEGIN_BB);
    let step_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_STEP_BB);
    cg.ir().cond_br(is_null, begin_bb, step_bb)?;

    // First entry: allocate the collector over the children buffer, store it.
    cg.ir().position(begin_bb);
    let children_gep =
        cg.ir()
            .struct_gep(frame_ty, frame_ptr, 1, labels::LL_JOIN_RESUME_CHILDREN_LOAD)?;
    let children_ptr = expect_ptr(
        cg.ir()
            .load(ptr_ty, children_gep, labels::LL_JOIN_RESUME_CHILDREN_LOAD)?,
        "join frame children field is a pointer",
    )?;
    let count_gep =
        cg.ir()
            .struct_gep(frame_ty, frame_ptr, 2, labels::LL_JOIN_RESUME_COUNT_LOAD)?;
    let count = expect_int(
        cg.ir()
            .load(i64_ty, count_gep, labels::LL_JOIN_RESUME_COUNT_LOAD)?,
        "join frame count field is i64",
    )?;
    let begin_ty = ptr_ty.fn_type(&[ptr_ty.into(), i64_ty.into()], false);
    let begin_fn = cg.declare_runtime_fn(symbol::JOIN_BEGIN, begin_ty)?;
    let begin_site = cg.ir().call(
        begin_fn,
        &[children_ptr.into(), count.into()],
        labels::LL_JOIN_RESUME_BEGIN_CALL,
    )?;
    let js_new = expect_ptr(
        cg.call_basic_value(begin_site, "axle_join_begin must return a pointer")?,
        "axle_join_begin returns a pointer",
    )?;
    cg.ir().store(js_gep, js_new)?;
    cg.ir().br(step_bb)?;

    // Step: one non-driving collection pass. Reload the (now non-null)
    // collector — dominates both predecessors without a phi.
    cg.ir().position(step_bb);
    let js = expect_ptr(
        cg.ir()
            .load(ptr_ty, js_gep, labels::LL_JOIN_RESUME_JS_LOAD)?,
        "join frame join-state field is a pointer",
    )?;
    let step_ty = i64_ty.fn_type(&[ptr_ty.into()], false);
    let step_fn = cg.declare_runtime_fn(symbol::JOIN_STEP, step_ty)?;
    let step_site = cg
        .ir()
        .call(step_fn, &[js.into()], labels::LL_JOIN_RESUME_STEP_CALL)?;
    let status = expect_int(
        cg.call_basic_value(step_site, "axle_join_step must return an i64")?,
        "axle_join_step returns an i64",
    )?;

    let pending_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_PENDING_BB);
    let settled_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_SETTLED_BB);
    let is_pending = cg.ir().int_compare(
        IntPredicate::EQ,
        status,
        cg.ir().const_exact(i64_ty, i128::from(JOIN_STEP_PENDING))?,
        labels::LL_JOIN_RESUME_IS_PENDING,
    )?;
    cg.ir().cond_br(is_pending, pending_bb, settled_bb)?;

    // Pending: park on a child (the step recorded the dep). Leave the state
    // at `START` and yield — the scheduler suspends a non-`DONE` machine.
    cg.ir().position(pending_bb);
    cg.ir().ret(Some(&i64_ty.const_zero()))?;

    // Settled: distinguish the thrown outcome from the all-values outcome.
    cg.ir().position(settled_bb);
    let threw_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_THREW_BB);
    let done_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_DONE_BB);
    let is_threw = cg.ir().int_compare(
        IntPredicate::EQ,
        status,
        cg.ir().const_exact(i64_ty, i128::from(JOIN_STEP_THREW))?,
        labels::LL_JOIN_RESUME_IS_THREW,
    )?;
    cg.ir().cond_br(is_threw, threw_bb, done_bb)?;

    // Thrown: reclaim the collector (re-stashing the first-by-order
    // exception), free the children buffer, store DONE and return 0. The
    // scheduler's post-resume check captures the pending exception into this
    // handle's `Done { exception }`.
    cg.ir().position(threw_bb);
    join_finish(cg, js, true)?;
    free_children(cg, frame_ty, frame_ptr)?;
    store_done(cg, frame_ty, frame_ptr)?;
    cg.ir().ret(Some(&i64_ty.const_zero()))?;

    // Done: narrow each raw child result to `T`, rebuild a real `T[]`, free
    // both scratch buffers and the collector, box the array pointer, done.
    cg.ir().position(done_bb);
    let take_ty = ptr_ty.fn_type(&[ptr_ty.into()], false);
    let take_fn = cg.declare_runtime_fn(symbol::JOIN_TAKE_RAW, take_ty)?;
    let take_site = cg
        .ir()
        .call(take_fn, &[js.into()], labels::LL_JOIN_RESUME_TAKE_RAW)?;
    let raw_ptr = expect_ptr(
        cg.call_basic_value(take_site, "axle_join_take_raw must return a pointer")?,
        "axle_join_take_raw returns a pointer",
    )?;
    let count_gep_done =
        cg.ir()
            .struct_gep(frame_ty, frame_ptr, 2, labels::LL_JOIN_RESUME_COUNT_LOAD)?;
    let count_done = expect_int(
        cg.ir()
            .load(i64_ty, count_gep_done, labels::LL_JOIN_RESUME_COUNT_LOAD)?,
        "join frame count field is i64",
    )?;

    let elem_storage_ty = cg.mcg.type_mapper.array_elem_storage_type(elem_result)?;
    let result_val = malloc_array_core(
        cg,
        elem_result,
        count_done,
        HirAllocStrategy::LibcMalloc,
        false,
    )?;
    let result_ptr = result_val.expect_pointer("join result array")?;

    // A raw kernel entry-alloca (not `cg.build_entry_alloca`): the latter
    // registers a matching `llvm.lifetime.end` against the *outer* function's
    // normal exit chain (`EmitState`'s tracking), which this synthesised,
    // separately-terminated join-resume function does not have — that mismatch
    // is a cross-function instruction reference LLVM rejects at verification.
    let j_slot = cg
        .ir()
        .alloca_in_entry(i64_ty, labels::LL_JOIN_RESUME_J_SLOT)?;
    cg.ir().store(j_slot, i64_ty.const_zero())?;
    let cond_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_COND_BB);
    let body_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_BODY_BB);
    let exit_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_EXIT_BB);
    cg.ir().br(cond_bb)?;

    cg.ir().position(cond_bb);
    let jv = expect_int(
        cg.ir().load(i64_ty, j_slot, labels::LL_JOIN_RESUME_JV)?,
        "join narrow counter is i64",
    )?;
    let in_range = cg.ir().int_compare(
        IntPredicate::ULT,
        jv,
        count_done,
        labels::LL_JOIN_RESUME_IN_RANGE,
    )?;
    cg.ir().cond_br(in_range, body_bb, exit_bb)?;

    cg.ir().position(body_bb);
    // SAFETY: `jv` is bounded by the `ULT jv, count` guard above; `raw_ptr`
    // is the element-0 pointer of a fresh `i64[count]` buffer built by
    // `axle_join_take_raw`.
    let raw_gep = unsafe {
        cg.ir().element_gep(
            ElemGep::Flat(i64_ty.into()),
            raw_ptr,
            jv,
            labels::LL_JOIN_RESUME_RAW_GEP,
        )?
    };
    let raw_elem = expect_int(
        cg.ir()
            .load(i64_ty, raw_gep, labels::LL_JOIN_RESUME_RAW_ELEM)?,
        "raw joined child result is i64",
    )?;
    let narrowed = narrow_i64_to_hir_type(cg, raw_elem, elem_result)?;
    let storage_v = widen_to_storage(cg, narrowed, elem_result)?;
    // SAFETY: `jv` is bounded by the same guard; `result_ptr` is the
    // element-0 pointer of the freshly allocated `T[count]` buffer.
    let dst_gep = unsafe {
        cg.ir().element_gep(
            ElemGep::Flat(elem_storage_ty),
            result_ptr,
            jv,
            labels::LL_JOIN_RESUME_DST_GEP,
        )?
    };
    cg.ir().store(dst_gep, storage_v)?;
    let next = cg.ir().int_add(
        jv,
        i64_ty.const_int(1, false),
        labels::LL_JOIN_RESUME_J_NEXT,
    )?;
    cg.ir().store(j_slot, next)?;
    cg.ir().br(cond_bb)?;

    cg.ir().position(exit_bb);
    let raw_base = dynamic_array_alloc_base(cg, raw_ptr)?;
    emit_buffer_free(cg, raw_base, None)?;
    join_finish(cg, js, false)?;
    free_children(cg, frame_ty, frame_ptr)?;

    let array_ty = HirType::Array {
        elem: Box::new(elem_result.clone()),
        size: ArraySize::Dynamic,
    };
    let boxed = widen_value_to_i64(cg, Some(result_val), &array_ty)?;
    store_done(cg, frame_ty, frame_ptr)?;
    cg.ir().ret(Some(&boxed))?;

    if let Some(block) = saved {
        cg.ir().position(block);
    }
    Ok(resume)
}

/// Reclaim the join collector `js`; `threw` re-stashes its first-by-order
/// exception onto this thread's slot first.
fn join_finish<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    js: PointerValue<'ctx>,
    threw: bool,
) -> Result<(), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let finish_ty = cg
        .context
        .void_type()
        .fn_type(&[ptr_ty.into(), i64_ty.into()], false);
    let finish_fn = cg.declare_runtime_fn(symbol::JOIN_FINISH, finish_ty)?;
    cg.ir().call(
        finish_fn,
        &[
            js.into(),
            cg.ir().const_exact(i64_ty, i128::from(threw))?.into(),
        ],
        labels::LL_JOIN_RESUME_FINISH,
    )?;
    Ok(())
}

/// Free the `JoinCreate`-owned children (futures) buffer read off the frame —
/// released exactly once, on each terminal step (thrown / done).
fn free_children<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame_ty: inkwell::types::StructType<'ctx>,
    frame_ptr: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let children_gep =
        cg.ir()
            .struct_gep(frame_ty, frame_ptr, 1, labels::LL_JOIN_RESUME_CHILDREN_LOAD)?;
    let children_ptr = expect_ptr(
        cg.ir()
            .load(ptr_ty, children_gep, labels::LL_JOIN_RESUME_CHILDREN_LOAD)?,
        "join frame children field is a pointer",
    )?;
    let children_base = dynamic_array_alloc_base(cg, children_ptr)?;
    emit_buffer_free(cg, children_base, None)
}

/// Store `ASYNC_STATE_DONE` into the frame's state word — the terminal marker
/// the scheduler reads to complete this handle.
fn store_done<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame_ty: inkwell::types::StructType<'ctx>,
    frame_ptr: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let state_gep = cg
        .ir()
        .struct_gep(frame_ty, frame_ptr, 0, labels::LL_JOIN_STATE_GEP)?;
    cg.ir().store(
        state_gep,
        cg.ir().const_exact(i64_ty, i128::from(ASYNC_STATE_DONE))?,
    )?;
    Ok(())
}
