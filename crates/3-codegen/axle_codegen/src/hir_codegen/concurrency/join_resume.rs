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
use crate::hir_codegen::concurrency::thunk::widen_value_to_i64;
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::mem::{dynamic_array_alloc_base, malloc_array_core};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{
    expect_int, expect_ptr, nth_param, CondGuard, CondGuardLabels, GuardedEdge, SplitLabels,
};
use axle_common::abi::{symbol, ASYNC_STATE_DONE, JOIN_STEP_PENDING, JOIN_STEP_THREW};
use axle_hir::{ArraySize, HirAllocStrategy, HirType};
use inkwell::basic_block::BasicBlock;
use inkwell::module::Linkage;
use inkwell::types::StructType;
use inkwell::values::{FunctionValue, PointerValue};
use inkwell::AddressSpace;
use inkwell::IntPredicate;

use super::join_create::join_frame_type;
use super::join_narrow::{narrow_children_into, NarrowWalk};

/// The synthesised function and the frame it reads.
///
/// The three travel together through every phase below, so they travel as one
/// rather than as three positionals threaded through five calls (CONV-014).
struct ResumeFrame<'ctx> {
    /// The `internal i64 (*mut u8)` function being built.
    f: FunctionValue<'ctx>,
    /// The coroutine frame's LLVM struct type.
    ty: StructType<'ctx>,
    /// This resume's frame pointer — the function's only parameter.
    ptr: PointerValue<'ctx>,
}

/// Whether the join settled by throwing, which decides what
/// [`join_finish`] does with the collector's stashed exception.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Settled {
    /// A child threw; the collector re-stashes the first-by-order exception.
    Threw,
    /// Every child produced a value.
    WithValues,
}

/// Synthesise the `internal i64 (*mut u8)` join-resume state machine for this
/// call site. Mirrors `thunk::build_thunk`'s add-function / append / position
/// dance: builds a wholly separate function, then restores the caller's
/// builder position so the outer lowering resumes undisturbed.
pub(super) fn build_join_resume<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem_result: &HirType,
) -> Result<FunctionValue<'ctx>, CodegenError> {
    let (frame, saved) = open_resume_fn(cg)?;

    let js_gep = cg
        .ir()
        .struct_gep(frame.ty, frame.ptr, 3, labels::LL_JOIN_RESUME_JS_LOAD)?;
    begin_collector_on_first_entry(cg, &frame, js_gep)?;

    // Reload the (now non-null) collector at the join of both predecessors —
    // it dominates them without a phi.
    let js = expect_ptr(
        cg.ir().load(
            cg.context.ptr_type(AddressSpace::default()),
            js_gep,
            labels::LL_JOIN_RESUME_JS_LOAD,
        )?,
        "join frame join-state field is a pointer",
    )?;
    let (threw_bb, done_bb) = step_and_park_if_pending(cg, &frame, js)?;

    emit_threw_path(cg, &frame, threw_bb, js)?;
    emit_done_path(cg, &frame, done_bb, js, elem_result)?;

    if let Some(block) = saved {
        cg.ir().position(block);
    }
    Ok(frame.f)
}

/// Declare the resume function, open its entry block and read its frame
/// parameter, answering the caller's block so the outer lowering can be
/// restored to it.
fn open_resume_fn<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
) -> Result<(ResumeFrame<'ctx>, Option<BasicBlock<'ctx>>), CodegenError> {
    cg.mcg.thunk_counter += 1;
    let name = symbol::join_resume_name(cg.mcg.thunk_counter);
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let ty = join_frame_type(cg);
    let f = cg.mcg.module.add_function(
        &name,
        i64_ty.fn_type(&[ptr_ty.into()], false),
        Some(Linkage::Internal),
    );

    let saved = cg.ir().insert_block();
    let entry = cg.ir().append_in(f, labels::LL_JOIN_RESUME_ENTRY);
    cg.ir().position(entry);

    let ptr = expect_ptr(nth_param(f, 0)?, "join-resume frame param is a pointer")?;
    Ok((ResumeFrame { f, ty, ptr }, saved))
}

/// Branch on whether the collector already exists — a null join-state field is
/// the first entry — and allocate it over the children buffer when it does
/// not. Leaves the builder at the block both paths continue into.
fn begin_collector_on_first_entry<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame: &ResumeFrame<'ctx>,
    js_gep: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());

    let js0 = expect_ptr(
        cg.ir()
            .load(ptr_ty, js_gep, labels::LL_JOIN_RESUME_JS_LOAD)?,
        "join frame join-state field is a pointer",
    )?;
    let is_null = cg.ir().is_null(js0, labels::LL_JOIN_RESUME_JS_IS_NULL)?;
    let guard = CondGuard::open(
        &cg.ir(),
        is_null,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: labels::LL_JOIN_RESUME_BEGIN_BB,
            join: labels::LL_JOIN_RESUME_STEP_BB,
        },
    )?;

    let children_ptr = load_children(cg, frame)?;
    let count_gep =
        cg.ir()
            .struct_gep(frame.ty, frame.ptr, 2, labels::LL_JOIN_RESUME_COUNT_LOAD)?;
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
    guard.close(&cg.ir())?;

    Ok(())
}

/// One non-driving collection pass, then the two-way branch on how it settled.
///
/// `JOIN_STEP_PENDING` returns straight from here with the frame state left at
/// `ASYNC_STATE_START`: the step already recorded which child the join parked
/// on, the scheduler suspends a non-`DONE` machine, and settling that child
/// re-queues it for the next step. Answers the thrown and all-values blocks.
fn step_and_park_if_pending<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame: &ResumeFrame<'ctx>,
    js: PointerValue<'ctx>,
) -> Result<(BasicBlock<'ctx>, BasicBlock<'ctx>), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());

    let step_ty = i64_ty.fn_type(&[ptr_ty.into()], false);
    let step_fn = cg.declare_runtime_fn(symbol::JOIN_STEP, step_ty)?;
    let step_site = cg
        .ir()
        .call(step_fn, &[js.into()], labels::LL_JOIN_RESUME_STEP_CALL)?;
    let status = expect_int(
        cg.call_basic_value(step_site, "axle_join_step must return an i64")?,
        "axle_join_step returns an i64",
    )?;

    // Parked on a child: the cold arm returns, the hot one carries on — the
    // guard skeleton, with the arm's body left here because it is a `ret`
    // rather than the one abort call the sibling door emits.
    let is_pending = cg.ir().int_compare(
        IntPredicate::EQ,
        status,
        cg.ir().const_exact(i64_ty, i128::from(JOIN_STEP_PENDING))?,
        labels::LL_JOIN_RESUME_IS_PENDING,
    )?;
    let parked = cg
        .ir()
        .guard_split(
            is_pending,
            &SplitLabels {
                abort_block: labels::LL_JOIN_RESUME_PENDING_BB,
                ok_block: labels::LL_JOIN_RESUME_SETTLED_BB,
            },
        )?
        .ok_or_else(|| internal_err(msg::JOIN_STEP_GUARD_FOLDED))?;
    cg.ir().ret(Some(&i64_ty.const_zero()))?;
    cg.ir().resume_after_guard(parked);

    // The second split is not a guard: both arms carry on, and the caller
    // fills each. So the blocks are named and handed back rather than entered.
    let threw_bb = cg.ir().append_in(frame.f, labels::LL_JOIN_RESUME_THREW_BB);
    let done_bb = cg.ir().append_in(frame.f, labels::LL_JOIN_RESUME_DONE_BB);
    let is_threw = cg.ir().int_compare(
        IntPredicate::EQ,
        status,
        cg.ir().const_exact(i64_ty, i128::from(JOIN_STEP_THREW))?,
        labels::LL_JOIN_RESUME_IS_THREW,
    )?;
    cg.ir().cond_br(is_threw, threw_bb, done_bb)?;

    Ok((threw_bb, done_bb))
}

/// Reclaim the collector, free the children buffer, mark the frame done and
/// return 0. The scheduler's post-resume check is what captures the pending
/// exception into this handle's `Done { exception }`.
fn emit_threw_path<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame: &ResumeFrame<'ctx>,
    threw_bb: BasicBlock<'ctx>,
    js: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    cg.ir().position(threw_bb);
    join_finish(cg, js, Settled::Threw)?;
    free_children(cg, frame)?;
    store_done(cg, frame)?;
    cg.ir().ret(Some(&cg.context.i64_type().const_zero()))?;
    Ok(())
}

/// Narrow each raw child result to `T`, rebuild a genuine `T[]`, free both
/// scratch buffers and the collector, box the array pointer through the
/// ordinary coroutine `Array` result convention, mark the frame done and
/// return it.
fn emit_done_path<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame: &ResumeFrame<'ctx>,
    done_bb: BasicBlock<'ctx>,
    js: PointerValue<'ctx>,
    elem_result: &HirType,
) -> Result<(), CodegenError> {
    cg.ir().position(done_bb);
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());

    let take_ty = ptr_ty.fn_type(&[ptr_ty.into()], false);
    let take_fn = cg.declare_runtime_fn(symbol::JOIN_TAKE_RAW, take_ty)?;
    let take_site = cg
        .ir()
        .call(take_fn, &[js.into()], labels::LL_JOIN_RESUME_TAKE_RAW)?;
    let raw = expect_ptr(
        cg.call_basic_value(take_site, "axle_join_take_raw must return a pointer")?,
        "axle_join_take_raw returns a pointer",
    )?;
    let count_gep =
        cg.ir()
            .struct_gep(frame.ty, frame.ptr, 2, labels::LL_JOIN_RESUME_COUNT_LOAD)?;
    let count = expect_int(
        cg.ir()
            .load(i64_ty, count_gep, labels::LL_JOIN_RESUME_COUNT_LOAD)?,
        "join frame count field is i64",
    )?;

    let elem_storage = cg.mcg.type_mapper.array_elem_storage_type(elem_result)?;
    let result_val =
        malloc_array_core(cg, elem_result, count, HirAllocStrategy::LibcMalloc, false)?;
    let dst = result_val.expect_pointer("join result array")?;

    narrow_children_into(
        cg,
        NarrowWalk {
            raw,
            dst,
            count,
            elem: elem_result,
            elem_storage,
        },
    )?;

    let raw_base = dynamic_array_alloc_base(cg, raw)?;
    emit_buffer_free(cg, raw_base, None)?;
    join_finish(cg, js, Settled::WithValues)?;
    free_children(cg, frame)?;

    let array_ty = HirType::Array {
        elem: Box::new(elem_result.clone()),
        size: ArraySize::Dynamic,
    };
    let boxed = widen_value_to_i64(cg, Some(result_val), &array_ty)?;
    store_done(cg, frame)?;
    cg.ir().ret(Some(&boxed))?;
    Ok(())
}

/// Read the frame's `JoinCreate`-owned children (futures) buffer.
fn load_children<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame: &ResumeFrame<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let children_gep =
        cg.ir()
            .struct_gep(frame.ty, frame.ptr, 1, labels::LL_JOIN_RESUME_CHILDREN_LOAD)?;
    Ok(expect_ptr(
        cg.ir()
            .load(ptr_ty, children_gep, labels::LL_JOIN_RESUME_CHILDREN_LOAD)?,
        "join frame children field is a pointer",
    )?)
}

/// Reclaim the join collector `js`. [`Settled::Threw`] re-stashes its
/// first-by-order exception onto this thread's slot first.
fn join_finish<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    js: PointerValue<'ctx>,
    settled: Settled,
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
            cg.ir()
                .const_exact(i64_ty, i128::from(settled == Settled::Threw))?
                .into(),
        ],
        labels::LL_JOIN_RESUME_FINISH,
    )?;
    Ok(())
}

/// Free the `JoinCreate`-owned children (futures) buffer read off the frame —
/// released exactly once, on each terminal step (thrown / done).
fn free_children<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame: &ResumeFrame<'ctx>,
) -> Result<(), CodegenError> {
    let children_ptr = load_children(cg, frame)?;
    let children_base = dynamic_array_alloc_base(cg, children_ptr)?;
    emit_buffer_free(cg, children_base, None)
}

/// Store `ASYNC_STATE_DONE` into the frame's state word — the terminal marker
/// the scheduler reads to complete this handle.
fn store_done<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame: &ResumeFrame<'ctx>,
) -> Result<(), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let state_gep = cg
        .ir()
        .struct_gep(frame.ty, frame.ptr, 0, labels::LL_JOIN_STATE_GEP)?;
    cg.ir().store(
        state_gep,
        cg.ir().const_exact(i64_ty, i128::from(ASYNC_STATE_DONE))?,
    )?;
    Ok(())
}
