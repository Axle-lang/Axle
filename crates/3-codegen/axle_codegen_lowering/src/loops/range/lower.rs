//! The range loop's orchestration: preheader, header φ, body, latch.
//!
//! Entry: a stamped [`RangeLoopPlan`] and a positioned builder. Exit: the
//! builder positioned on the loop's exit block, the induction binding removed
//! from scope, and every block the loop opened terminated.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::HirRangeBinary;

use axle_codegen_llvm_kernel::ir::{Block, PhiSeal, Value};
use axle_codegen_llvm_kernel::regions::LoopSkeleton;

use super::blocks::{continue_target, open_range_blocks};
use super::compare::{emit_range_compare, unpack_range_pattern, RangeCompare};
use super::latch::{
    emit_range_increment_in_body_tail, emit_range_update, InductionStep, LatchOverflow,
};
use super::plan::RangeLoopPlan;
use crate::error::{internal_err, msg, CodegenError};
use crate::expr::range_value::UpperBound;
use crate::labels;
use crate::loops::emit::{lower_iteration, IterationSites};
use crate::loops::precheck;
use crate::slot::LocalSlot;
use crate::{numeric, ProgramCodegen};

/// Lowers `for x of (lo..hi)` as `i = lo; while i < hi { body; i += 1; }` with
/// `i` carried as a φ-driven SSA value (no alloca).
///
/// The φ sits in the header and the back-edge comes from the increment helpers;
/// [`RangeLoopPlan::body_has_outer_continue`] decides whether `i += 1` gets its
/// own `update` block or folds into the body's tail.
///
/// Sema's `array_idioms` rewrites the memset / memcpy / memmove shapes into
/// `HirStmtKind::ArrayFill` / `ArrayCopy` / `ArrayMove` before codegen, and the
/// statement dispatcher routes those to `loops::bulk`.
///
/// # Errors
/// An `internal_err` when sema routed a non-integer range or an unbound
/// induction local here.
pub(in crate::loops) fn for_of_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    plan: &RangeLoopPlan<'_>,
) -> Result<(), CodegenError> {
    let (local_id, range) = unpack_range_pattern(plan.pattern, plan.iterable)?;

    // Sema's `hir_checks::range_check` rejects a floating-point range (E0518).
    if !plan.elem_ty.is_integer() {
        return Err(internal_err(msg::FOR_OF_RANGE_ELEM_NOT_INTEGER));
    }
    let ll_elem = cg.mcg.type_mapper.map(plan.elem_ty)?;

    let (lo_val, preheader_bb) = seed_preheader(cg, range, plan)?;
    let blocks = open_range_blocks(cg, plan)?;
    cg.ir().br(blocks.header)?;

    // The φ is built empty so the body reads `i` as a direct SSA value before
    // the back-edge exists; its edges are added at the latch below.
    cg.ir().position(blocks.header);
    let mut phi = cg.ir().phi_seal(ll_elem, labels::LL_LOOP_IND_LOAD)?;
    let i_value: Value<'ctx> = phi.value();
    cg.state
        .bindings
        .locals
        .insert(local_id.0, LocalSlot::Direct(i_value));

    let upper = UpperBound::of(range);
    emit_range_compare(
        cg,
        RangeCompare {
            i_value,
            elem_ty: plan.elem_ty,
            hi_expr: &range.hi,
            upper,
            body_bb: blocks.body,
            exit_bb: blocks.exit,
            signedness: RangeCompare::reading_of(range.signedness),
            trip_count: plan.trip_count,
        },
    )?;

    let sites = IterationSites {
        body_bb: blocks.body,
        // The dedicated update block when the body needs one, else the body's
        // own tail, which folds the increment in place.
        continue_target: continue_target(&blocks),
        exit_bb: blocks.exit,
    };
    lower_iteration(cg, sites, plan.body, plan.scope)?;

    let step = InductionStep {
        induction: i_value,
        header_bb: blocks.header,
        exit_bb: blocks.exit,
        vectorize_hint: plan.vectorize_hint,
        overflow: LatchOverflow::of(
            range,
            upper,
            plan.elem_ty.scalar_signedness(),
            plan.inclusive_step,
        ),
    };
    let (next_value, increment_bb) = emit_increment(cg, &blocks, step)?;

    // Wiring the φ needs both predecessors terminated: the preheader by its
    // branch into the header, the increment block by its back-edge.
    phi.add_incoming(lo_val, preheader_bb)
        .add_incoming(next_value, increment_bb);
    close_induction(cg, phi, local_id)?;
    cg.ir().position(blocks.exit);
    Ok(())
}

/// Lowers the low bound and the hoisted bounds prechecks, answering the seed
/// value and the block the φ's preheader edge comes from.
///
/// The prechecks are emitted **before** the preheader block is captured: each
/// guard lands its fall-through on a fresh `ok` block, and that final block is
/// what the φ names, with `lo_val` dominating it. One `hi <= arr.length` trap
/// per array here is what lets `hir_analyses::loop_bounds_hoist` elide the
/// per-iteration guards.
fn seed_preheader<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    range: &HirRangeBinary,
    plan: &RangeLoopPlan<'_>,
) -> Result<(Value<'ctx>, Block<'ctx>), CodegenError> {
    let lo_val = cg.lower_expr(&range.lo)?;
    let lo_val = numeric::coerce_numeric(cg, lo_val, &range.lo.ty, plan.elem_ty)?;

    precheck::emit_bounds_prechecks(cg, plan.bounds_prechecks)?;

    let preheader = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::FOR_OF_RANGE_NO_INSERT_BLOCK))?;
    Ok((lo_val, preheader))
}

/// Emits the induction step, answering the incremented value and the block it
/// was emitted in: the φ's back-edge predecessor, the update block when there is
/// one and the body's tail when the increment folded into it.
fn emit_increment<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    blocks: &LoopSkeleton<'ctx>,
    step: InductionStep<'ctx>,
) -> Result<(Value<'ctx>, Block<'ctx>), CodegenError> {
    match blocks.update {
        Some(update) => Ok((emit_range_update(cg, update, step)?, update)),
        None => emit_range_increment_in_body_tail(cg, blocks.body, step),
    }
}

/// Seals the φ and drops the induction binding, which is out of scope past the
/// loop's exit.
fn close_induction(
    cg: &mut ProgramCodegen<'_, '_>,
    phi: PhiSeal<'_>,
    local_id: LocalId,
) -> Result<(), CodegenError> {
    // `i_value` was taken before sealing, the body having read it before the
    // back-edge was wired.
    phi.seal()?;

    // An unbound or already removed `LocalId` is an error, not a release-mode crash.
    if cg.state.bindings.locals.remove(&local_id.0).is_none() {
        return Err(internal_err(msg::FOR_OF_RANGE_INDUCTION_UNBOUND));
    }
    Ok(())
}
