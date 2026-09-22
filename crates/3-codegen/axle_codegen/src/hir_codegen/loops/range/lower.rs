//! The range loop's orchestration: preheader, header φ, body, latch.
//!
//! Entry: a stamped [`RangeLoopPlan`] and a positioned builder. Exit: the
//! builder positioned on the loop's exit block, the induction binding removed
//! from scope, and every block the loop opened terminated.

use axle_hir::{HirBoundsPrecheck, HirRangeBinary, HirType, LocalId};

use axle_codegen_kernel::ir::{Block, PhiSeal, Value};

use super::blocks::RangeBlocks;
use super::body::{emit_range_body, RangeBodySites};
use super::compare::{emit_range_compare, unpack_range_pattern, RangeCompare};
use super::latch::{emit_range_increment_in_body_tail, emit_range_update, InductionNuw};
use super::plan::{compare_signedness, induction_nuw, RangeLoopPlan};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::loops::precheck;
use crate::hir_codegen::slot::LocalSlot;
use crate::hir_codegen::{numeric, ProgramCodegen};
use crate::labels;

/// Lower `for x of (lo..hi)` when the iterable
/// is a `HirType::Range(_)` whose producing expression is a
/// `HirExprKind::RangeBinary`. Emits the canonical
///   i = lo; while i < hi { body; i += 1; }
/// shape with `i` carried as a phi-driven SSA value (no alloca).
///
/// Falls back to `Err(internal_err(...))` when the iterable isn't the
/// expected RangeBinary shape — sema must only route here if it is.
///
/// Pipeline:
///
/// 1. [`unpack_range_pattern`] — destructure `pattern` + `iterable`
///    into the induction `LocalId` and the `HirRangeBinary`.
/// 2. [`RangeBlocks::open`] — always `header` / `body` / `exit`, plus an
///    optional `update` block when the body can `continue`
///    (see [`RangeLoopPlan::body_has_outer_continue`]).
/// 3. Header phi for `i`, bounds compare against `hi` (see
///    [`emit_range_compare`]), branch to body or exit.
/// 4. [`emit_range_body`] — push loop ctx, mark the arena when the
///    loop is per-iteration scoped, lower body, rewind. Does NOT
///    emit the trailing branch — the increment helpers do.
/// 5. Increment + back-edge:
///    * [`emit_range_update`] when a dedicated `update_bb` exists.
///    * [`emit_range_increment_in_body_tail`] otherwise — folds
///      `i = i + 1` into the body's tail BB.
///
/// Memset / memcpy / memmove idiom recognition happens in sema, not
/// here: `transforms::array_idioms` rewrites the matching `for-of`
/// shapes into `HirStmtKind::ArrayFill` / `HirStmtKind::ArrayCopy` /
/// `HirStmtKind::ArrayMove` before codegen runs, and the statement
/// dispatcher routes those directly to `loops::idiom`'s
/// `lower_array_fill` / `lower_array_copy`.
///
/// # Errors
/// Propagates any IR-emission failure, and surfaces an `internal_err`
/// when sema routed a non-integer range or an unbound induction local
/// here.
pub(in crate::hir_codegen) fn for_of_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    plan: &RangeLoopPlan<'_>,
) -> Result<(), CodegenError> {
    let (local_id, range) = unpack_range_pattern(plan.pattern, plan.iterable)?;

    // The induction φ steps by 1 and is compared and incremented as an
    // integer. A floating-point range has no valid lowering here; sema's
    // `hir_checks::range_check` rejects it with E0518, so reaching this point
    // with a non-integer element is an invariant breach — surfaced as a typed
    // error here rather than as a narrowing refusal several frames down.
    if !plan.elem_ty.is_integer() {
        return Err(internal_err(msg::FOR_OF_RANGE_ELEM_NOT_INTEGER));
    }
    let ll_elem = cg.mcg.type_mapper.map(plan.elem_ty)?;

    let (lo_val, preheader_bb) = seed_preheader(cg, range, plan.elem_ty, plan.bounds_prechecks)?;
    let blocks = RangeBlocks::open(cg, plan)?;
    cg.ir().br(blocks.header)?;

    // Header: the φ is built empty first, so the body reads `i` as a direct
    // SSA value before the back-edge incoming exists; the edges are added at
    // the latch below.
    cg.ir().position(blocks.header);
    let mut phi = cg.ir().phi_seal(ll_elem, labels::LL_LOOP_IND_LOAD)?;
    let i_value: Value<'ctx> = phi.value();
    cg.state
        .bindings
        .locals
        .insert(local_id.0, LocalSlot::Direct(i_value));

    emit_range_compare(
        cg,
        RangeCompare {
            i_value,
            elem_ty: plan.elem_ty,
            hi_expr: &range.hi,
            inclusive: range.inclusive,
            body_bb: blocks.body,
            exit_bb: blocks.exit,
            signedness: compare_signedness(range.signedness),
            trip_count: plan.trip_count,
        },
    )?;

    emit_range_body(
        cg,
        RangeBodySites {
            body_bb: blocks.body,
            // `continue` lands on whichever block runs the increment — the
            // dedicated update block when the body needs one, otherwise the
            // body's own tail, which folds the increment in place.
            continue_target: blocks.continue_target(),
            exit_bb: blocks.exit,
        },
        plan,
    )?;

    let (next_value, increment_bb) =
        emit_increment(cg, &blocks, i_value, plan, induction_nuw(range.signedness))?;

    // Both predecessors terminate by this point — the preheader with its
    // branch into the header, the increment block with its back-edge — which
    // is the condition for wiring the φ at all.
    phi.add_incoming(lo_val, preheader_bb)
        .add_incoming(next_value, increment_bb);
    close_induction(cg, phi, local_id)?;
    cg.ir().position(blocks.exit);
    Ok(())
}

/// Lower the low bound and discharge the hoisted bounds prechecks, answering
/// the seed value and the block the φ's preheader edge comes from.
///
/// The prechecks are emitted **before** the preheader block is captured: each
/// guard lands its fall-through on a fresh `ok` block, and that final block is
/// what the φ names — `lo_val` dominates it. One `hi <= arr.length` trap per
/// array here is what lets the per-iteration guards be `Elided`, stamped by
/// `hir_analyses::loop_bounds_hoist`.
fn seed_preheader<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    range: &HirRangeBinary,
    elem_ty: &HirType,
    bounds_prechecks: &[HirBoundsPrecheck],
) -> Result<(Value<'ctx>, Block<'ctx>), CodegenError> {
    // Sema marks the for-of induction variable `Const` — bound once per
    // iteration, never written — which is what lets `i` be carried as a
    // φ-driven SSA value rather than an alloca, the shape `mem2reg` would
    // produce at `-O1`.
    let lo_val = cg.lower_expr(&range.lo)?;
    let lo_val = numeric::coerce_numeric(cg, lo_val, elem_ty)?;

    precheck::emit_bounds_prechecks(cg, bounds_prechecks)?;

    let preheader = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::FOR_OF_RANGE_NO_INSERT_BLOCK))?;
    Ok((lo_val, preheader))
}

/// Emit the induction step, answering the incremented value and the block it
/// was emitted in — the φ's back-edge predecessor, which is the update block
/// when there is one and the body's tail when the increment folded into it.
fn emit_increment<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    blocks: &RangeBlocks<'ctx>,
    i_value: Value<'ctx>,
    plan: &RangeLoopPlan<'_>,
    induction_nuw: InductionNuw,
) -> Result<(Value<'ctx>, Block<'ctx>), CodegenError> {
    match blocks.update {
        Some(update) => Ok((
            emit_range_update(
                cg,
                update,
                i_value,
                blocks.header,
                plan.vectorize_hint,
                induction_nuw,
            )?,
            update,
        )),
        None => emit_range_increment_in_body_tail(
            cg,
            blocks.body,
            i_value,
            blocks.header,
            plan.vectorize_hint,
            induction_nuw,
        ),
    }
}

/// Seal the φ and drop the induction binding, which is out of scope past the
/// loop's exit.
fn close_induction(
    cg: &mut ProgramCodegen<'_, '_>,
    phi: PhiSeal<'_>,
    local_id: LocalId,
) -> Result<(), CodegenError> {
    // The non-empty-φ invariant. The joined value was already taken as
    // `i_value`, the body having read it before the back-edge was wired.
    phi.seal()?;

    // A `LocalId` that was never bound — or already removed — gets a
    // diagnostic rather than a release-mode crash.
    if cg.state.bindings.locals.remove(&local_id.0).is_none() {
        return Err(internal_err(msg::FOR_OF_RANGE_INDUCTION_UNBOUND));
    }
    Ok(())
}
