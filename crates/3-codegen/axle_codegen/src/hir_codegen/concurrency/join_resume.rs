//! `JoinCreate`'s resume-function synthesis — the state-machine half of the
//! join lowering (`join_create.rs` owns the entry lowering + frame build).
//!
//! [`build_join_resume`] emits the `internal i64 (*mut u8)` function
//! `join_create` registers via `axle_coro_create`. It is a **suspending**
//! machine: driving every child inline from within a resume deadlocks against
//! the enclosing resume batch (see `axle_runtime::coro::join`). Each resume
//! takes one `axle_join_step` and branches three ways — pending (park), threw,
//! or done (narrow the results into a `T[]`).
//!
//! Both terminal paths null the collector slot: the scheduler runs the frame's
//! teardown right after, over the descriptor meant for a `.timeout` cancel, and
//! a reclaimed slot left non-null would be released twice.

use axle_common::abi::{symbol, ASYNC_STATE_DONE, JOIN_STEP_PENDING, JOIN_STEP_THREW};
use axle_common::IntBits;
use axle_hir::{ArraySize, HirAllocStrategy, HirType};

use axle_codegen_kernel::bounds::SplitLabels;
use axle_codegen_kernel::calls::{CallArgs, FnParams};
use axle_codegen_kernel::compare::IntCmp;
use axle_codegen_kernel::ir::{Addr, Block, Function, Int, Pointer};
use axle_codegen_kernel::regions::{SynthFn, SynthFnPlan};
use axle_codegen_kernel::types::StructRepr;
use axle_codegen_kernel::{calls, downcast};

use super::join_create::{join_frame_type, JoinFrameField};
use super::join_narrow::{narrow_children_into, NarrowWalk};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::concurrency::thunk::widen_value_to_i64;
use crate::hir_codegen::ctx::llvm_helpers::ExpectPointer;
use crate::hir_codegen::mem::{malloc_array_core, DataInit};
use crate::hir_codegen::runtime::returned;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// The synthesised function and the frame it reads.
struct ResumeFrame<'ctx> {
    /// The `internal i64 (*mut u8)` function being built.
    f: Function<'ctx>,
    /// The coroutine frame's LLVM struct type.
    ty: StructRepr<'ctx>,
    /// This resume's frame pointer — the function's only parameter.
    ptr: Pointer<'ctx>,
}

/// Synthesise the `internal i64 (*mut u8)` join-resume state machine for this
/// call site — a wholly separate function, built in the middle of the caller's
/// body and handed back once that body's insertion point is restored.
pub(super) fn build_join_resume<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem_result: &HirType,
) -> Result<Function<'ctx>, CodegenError> {
    let (frame, synth) = open_resume_fn(cg)?;

    let collector_gep = frame_slot(
        cg,
        &frame,
        JoinFrameField::Collector,
        labels::LL_JOIN_RESUME_COLLECTOR_LOAD,
    )?;
    let collector = cg
        .ir()
        .load_ptr_at(collector_gep, labels::LL_JOIN_RESUME_COLLECTOR_LOAD)?;
    let (threw_bb, done_bb) = step_and_park_if_pending(cg, &frame, collector)?;

    let resume = Resume {
        frame: &frame,
        collector,
    };
    resume.emit_threw_path(cg, threw_bb)?;
    resume.emit_done_path(cg, done_bb, elem_result)?;

    Ok(synth.close(&cg.ir()))
}

/// Declare the resume function, open its entry block and read its frame
/// parameter. The returned [`SynthFn`] holds the caller's position, and its
/// `close` puts the outer lowering back there.
fn open_resume_fn<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
) -> Result<(ResumeFrame<'ctx>, SynthFn<'ctx>), CodegenError> {
    cg.mcg.thunk_counter += 1;
    let name = symbol::join_resume_name(cg.mcg.thunk_counter);
    let i64_ty = cg.types().int(IntBits::B64);
    let ptr_ty = cg.pointer_type();
    let ty = join_frame_type(cg);

    let synth = SynthFn::open(
        &cg.ir(),
        &cg.mcg.module,
        SynthFnPlan {
            name: &name,
            signature: FnParams::new().and(ptr_ty).fn_type(i64_ty),
            entry: labels::LL_JOIN_RESUME_ENTRY,
        },
    )?;
    let f = synth.function();

    let ptr = downcast::expect_ptr(
        calls::nth_param(f, 0)?,
        msg::JOIN_RESUME_FRAME_PARAM_IS_A_POINTER,
    )?;
    Ok((ResumeFrame { f, ty, ptr }, synth))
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
    collector: Pointer<'ctx>,
) -> Result<(Block<'ctx>, Block<'ctx>), CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);

    let step_fn = cg.declare_runtime(symbol::JOIN_STEP)?;
    let step_site = cg.ir().call(
        step_fn,
        &CallArgs::new().and(collector),
        labels::LL_JOIN_RESUME_STEP_CALL,
    )?;
    let status = returned::of_call::<Int>(step_site, symbol::JOIN_STEP)?;

    // Parked on a child: the guard split's cold arm leaves, here by `ret`.
    let is_pending = cg.ir().int_compare(
        IntCmp::Eq,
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
    cg.ir().ret(Some(i64_ty.const_zero().into()))?;
    cg.ir().resume_after_guard(parked);

    // Not a guard: both arms carry on, filled by the caller.
    let threw_bb = cg.ir().append_in(frame.f, labels::LL_JOIN_RESUME_THREW_BB);
    let done_bb = cg.ir().append_in(frame.f, labels::LL_JOIN_RESUME_DONE_BB);
    let is_threw = cg.ir().int_compare(
        IntCmp::Eq,
        status,
        cg.ir().const_exact(i64_ty, i128::from(JOIN_STEP_THREW))?,
        labels::LL_JOIN_RESUME_IS_THREW,
    )?;
    cg.ir().cond_br(is_threw, threw_bb, done_bb)?;

    Ok((threw_bb, done_bb))
}

/// One resume's frame and the collector loaded from it, which both terminal
/// paths reclaim.
struct Resume<'a, 'ctx> {
    frame: &'a ResumeFrame<'ctx>,
    collector: Pointer<'ctx>,
}

impl<'ctx> Resume<'_, 'ctx> {
    /// Reclaim the collector, mark the frame done and return 0. The scheduler's
    /// post-resume check is what captures the pending exception into this
    /// handle's `Done { exception }`.
    fn emit_threw_path(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        threw_bb: Block<'ctx>,
    ) -> Result<(), CodegenError> {
        cg.ir().position(threw_bb);
        join_finish(cg, self.frame, self.collector)?;
        store_done(cg, self.frame)?;
        cg.ir()
            .ret(Some(cg.types().int(IntBits::B64).const_zero().into()))?;
        Ok(())
    }

    /// Narrow each raw child result to `T` into a fresh `T[]`, reclaim the
    /// collector, box the array pointer through the ordinary coroutine `Array`
    /// result convention, mark the frame done and return it.
    ///
    /// The raw results are read in place and freed with the collector in
    /// [`join_finish`]. Asking for them hands the values on, so it comes after
    /// the destination is allocated.
    fn emit_done_path(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        done_bb: Block<'ctx>,
        elem_result: &HirType,
    ) -> Result<(), CodegenError> {
        let collector = self.collector;
        cg.ir().position(done_bb);

        let count_fn = cg.declare_runtime(symbol::JOIN_COUNT)?;
        let count_site = cg.ir().call(
            count_fn,
            &CallArgs::new().and(collector),
            labels::LL_JOIN_RESUME_COUNT_CALL,
        )?;
        let count = returned::of_call::<Int>(count_site, symbol::JOIN_COUNT)?;

        let elem_storage = cg.mcg.type_mapper.array_elem_storage_type(elem_result)?;
        let result_val = malloc_array_core(
            cg,
            elem_result,
            count,
            HirAllocStrategy::LibcMalloc,
            DataInit::Uninitialised,
        )?;
        let dst = result_val.expect_pointer(msg::JOIN_RESULT_ARRAY)?;

        let results_fn = cg.declare_runtime(symbol::JOIN_RESULTS)?;
        let results_site = cg.ir().call(
            results_fn,
            &CallArgs::new().and(collector),
            labels::LL_JOIN_RESUME_RESULTS_CALL,
        )?;
        let results = returned::of_call::<Pointer>(results_site, symbol::JOIN_RESULTS)?;

        narrow_children_into(
            cg,
            NarrowWalk {
                results,
                dst,
                count,
                elem: elem_result,
                elem_storage,
            },
        )?;

        join_finish(cg, self.frame, collector)?;

        let boxed = JoinedArray { elem: elem_result }.widen_into_slot(cg, dst)?;
        store_done(cg, self.frame)?;
        cg.ir().ret(Some(boxed.into()))?;
        Ok(())
    }
}

/// The `T[]` a finished join hands its consumer.
///
/// It crosses the result slot exactly as an awaited `T[]` does, so the `await`
/// that narrows it reads one encoding for both.
struct JoinedArray<'a> {
    elem: &'a HirType,
}

impl JoinedArray<'_> {
    fn widen_into_slot<'ctx>(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        array: Pointer<'ctx>,
    ) -> Result<Int<'ctx>, CodegenError> {
        let ty = HirType::Array {
            elem: Box::new(self.elem.clone()),
            size: ArraySize::Dynamic,
        };
        widen_value_to_i64(cg, Some(array.into()), &ty)
    }
}

/// The address of one of the join frame's slots.
fn frame_slot<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame: &ResumeFrame<'ctx>,
    field: JoinFrameField,
    label: &str,
) -> Result<Addr<'ctx>, CodegenError> {
    Ok(cg
        .ir()
        .struct_gep(frame.ty, frame.ptr, field.index(), label)?)
}

/// Reclaim the join collector and null its frame slot, so the teardown that
/// follows this resume finds nothing to release. The collector re-stashes its
/// first-by-order exception, if any, itself.
fn join_finish<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame: &ResumeFrame<'ctx>,
    collector: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let finish_fn = cg.declare_runtime(symbol::JOIN_FINISH)?;
    cg.ir().call(
        finish_fn,
        &CallArgs::new().and(collector),
        labels::LL_JOIN_RESUME_FINISH,
    )?;
    let collector_gep = frame_slot(
        cg,
        frame,
        JoinFrameField::Collector,
        labels::LL_JOIN_RESUME_COLLECTOR_CLEAR,
    )?;
    cg.ir()
        .store_at(collector_gep, cg.pointer_type().const_null())?;
    Ok(())
}

/// Store `ASYNC_STATE_DONE` into the frame's state word — the terminal marker
/// the scheduler reads to complete this handle.
fn store_done<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame: &ResumeFrame<'ctx>,
) -> Result<(), CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let state_gep = frame_slot(cg, frame, JoinFrameField::State, labels::LL_JOIN_STATE_GEP)?;
    cg.ir().store_at(
        state_gep,
        cg.ir().const_exact(i64_ty, i128::from(ASYNC_STATE_DONE))?,
    )?;
    Ok(())
}
