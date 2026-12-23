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

use axle_common::abi::{symbol, JOIN_STEP_PENDING, JOIN_STEP_THREW, MACHINE_STATE_DONE};
use axle_common::{DataInit, IntBits};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::HirAllocStrategy;

use axle_codegen_llvm_kernel::bounds::SplitLabels;
use axle_codegen_llvm_kernel::calls::{CallArgs, FnParams};
use axle_codegen_llvm_kernel::compare::IntCmp;
use axle_codegen_llvm_kernel::ir::{Addr, Block, Function, Int, Pointer};
use axle_codegen_llvm_kernel::regions::{SynthFn, SynthFnPlan};
use axle_codegen_llvm_kernel::types::StructRepr;
use axle_codegen_llvm_kernel::{calls, downcast};

use super::join_create::{join_frame_type, JoinFrameField};
use super::join_narrow::{narrow_children_into, NarrowWalk};
use crate::concurrency::thunk::widen_value_to_i64;
use crate::ctx::llvm_helpers::ExpectPointer;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::mem::new_array_core;
use crate::runtime::returned;
use crate::ProgramCodegen;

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
/// [`JOIN_STEP_PENDING`] returns straight from here with the frame state left
/// at `MACHINE_STATE_START`: the step already recorded which child the join
/// parked on, the scheduler suspends a non-`DONE` machine, and settling that
/// child re-queues it for the next step. Answers the thrown and all-values
/// blocks.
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
        let result_val = new_array_core(
            cg,
            elem_result,
            count,
            HirAllocStrategy::LibcUnzeroed,
            DataInit::Unzeroed,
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

/// Store [`MACHINE_STATE_DONE`] into the frame's state word — the terminal marker
/// the scheduler reads to complete this handle.
fn store_done<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame: &ResumeFrame<'ctx>,
) -> Result<(), CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let state_gep = frame_slot(cg, frame, JoinFrameField::State, labels::LL_JOIN_STATE_GEP)?;
    cg.ir().store_at(
        state_gep,
        cg.ir()
            .const_exact(i64_ty, i128::from(MACHINE_STATE_DONE))?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind, HirJoinCreate};
    use axle_hir::program::HirProgram;
    use axle_hir_exports::StdlibMetadata;

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::Context;

    use super::*;
    use crate::concurrency::join_create::join_create;
    use crate::CodegenOptions;

    /// A `ProgramCodegen` over an empty program, positioned in a `void` probe entry
    /// that stands for the frame awaiting the join.
    fn probe_cg<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "join_resume_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed for an empty HIR program");
        let probe = cg.mcg.module.declare_function(
            "probe",
            FnParams::new().fn_type_void(context.types()),
            None,
        );
        let entry = cg.ir().append_in(probe, "entry");
        cg.ir().position(entry);
        cg
    }

    /// The printed definition of the first function whose header contains `needle`,
    /// through its closing brace.
    fn definition_of(ir: &str, needle: &str) -> String {
        let mut body = String::new();
        let mut inside = false;
        for line in ir.lines() {
            if !inside && line.starts_with("define") && line.contains(needle) {
                inside = true;
            }
            if inside {
                body.push_str(line);
                body.push('\n');
                if line == "}" {
                    break;
                }
            }
        }
        body
    }

    /// The call sites of the runtime entry `runtime_symbol` in a function body. A
    /// declaration is not a call site, so the body alone is counted.
    fn calls_to(body: &str, runtime_symbol: &str) -> usize {
        body.matches(&format!("@{runtime_symbol}(")).count()
    }

    /// Lowers an `Future::all` join over `elem` results inside a probe frame, and returns the
    /// printed module once the probe has returned and the module verified.
    fn join_ir(context: &Context, elem: HirType) -> String {
        let hir = HirProgram::default();
        let mut cg = probe_cg(context, &hir);
        let slot = cg
            .ir()
            .slot_in_entry(
                context.types().int(IntBits::B64),
                labels::LL_ARENA_CURSOR_SLOT,
            )
            .expect("the probe frame takes an arena cursor slot");
        cg.state.bindings.arena_cursor_slot = Some(slot);
        let futures = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Ptr(None),
            HirExprKind::NullLiteral,
        );
        join_create(&mut cg, &HirJoinCreate::new(Box::new(futures), elem))
            .expect("a join must lower");
        cg.ir().ret(None).expect("terminate the probe");
        cg.mcg
            .module
            .verify()
            .expect("the join's resume function must verify");
        cg.mcg.module.ir_text()
    }

    /// One join is one resume function: the scheduler steps the machine through a
    /// single function, so a second definition would be a second machine.
    #[test]
    fn test_join_create_defines_one_resume_function_per_join() {
        let context = Context::new();
        let ir = join_ir(&context, HirType::I32);

        let defines = ir
            .lines()
            .filter(|line| line.starts_with("define") && line.contains(symbol::JOIN_RESUME_PREFIX))
            .count();

        assert_eq!(
            defines, 1,
            "one join must define exactly one resume function"
        );
    }

    /// The step runs inside the resume function, and the frame that awaits the join
    /// keeps no step call of its own.
    #[test]
    fn test_join_resume_steps_the_join_in_its_own_function_not_in_the_awaiting_frame() {
        let context = Context::new();
        let ir = join_ir(&context, HirType::I32);
        let resume = definition_of(&ir, symbol::JOIN_RESUME_PREFIX);
        let probe = definition_of(&ir, "@probe(");

        assert_eq!(
            calls_to(&resume, symbol::JOIN_STEP),
            1,
            "each resume takes exactly one step of the join"
        );
        assert_eq!(
            calls_to(&probe, symbol::JOIN_STEP),
            0,
            "the awaiting frame must not step the join itself"
        );
    }

    /// The threw path and the done path both reclaim the collector: the scheduler
    /// tears the frame down right after either, so a missed reclaim leaks the join.
    #[test]
    fn test_join_resume_finishes_the_collector_on_both_terminal_paths() {
        let context = Context::new();
        let ir = join_ir(&context, HirType::I32);
        let resume = definition_of(&ir, symbol::JOIN_RESUME_PREFIX);

        assert_eq!(
            calls_to(&resume, symbol::JOIN_FINISH),
            2,
            "the threw path and the done path must each reclaim the collector"
        );
    }

    /// Only the done path reads the children, so the count and the results are each
    /// read once there — for a scalar element and for a boxed one alike.
    #[test]
    fn test_join_resume_counts_and_collects_the_children_once_for_each_element_shape() {
        let context = Context::new();
        let elements = [
            HirType::I32,
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Static(4),
            },
        ];

        for elem in elements {
            let ir = join_ir(&context, elem.clone());
            let resume = definition_of(&ir, symbol::JOIN_RESUME_PREFIX);

            assert_eq!(
                calls_to(&resume, symbol::JOIN_COUNT),
                1,
                "the done path sizes the result array from one count of {elem:?}"
            );
            assert_eq!(
                calls_to(&resume, symbol::JOIN_RESULTS),
                1,
                "the done path reads the child results once for {elem:?}"
            );
        }
    }
}
