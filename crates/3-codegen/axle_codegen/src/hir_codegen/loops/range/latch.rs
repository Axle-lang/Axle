//! Induction step and back-edge emission for the range loop.
//!
//! The `for-of` range engine carries its induction as a header φ, so closing
//! the iteration (increment, `!llvm.loop` metadata, branch back to the header)
//! is a unit of its own, separate from the body lowering before it.

use axle_common::VectorizeHint;
use axle_hir::RangeSignedness;

use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Block, Int, Value};
use axle_codegen_kernel::widths::{FlaggedOp, IntWrapFlags};

use crate::error::CodegenError;
use crate::hir_codegen::loops::metadata;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

impl InductionNuw {
    /// The answer for a range's `RangeSignedness` stamp, the one that decides the
    /// header compare's reading: a range that can start negative steps through
    /// `-1 → 0`, where a `nuw` add poisons the φ the header branches on.
    pub(super) fn of(stamp: RangeSignedness) -> Self {
        match stamp {
            RangeSignedness::BothNonNeg => Self::Allowed,
            RangeSignedness::MixedSigned => Self::Forbidden,
        }
    }
}

/// Whether the induction step may carry `nuw` (no-unsigned-wrap). Sound only
/// when sema proved both range bounds ≥ 0 (`RangeSignedness::BothNonNeg`): a
/// range that can start negative (`for i of -5..5`) steps through `-1 → 0`, an
/// unsigned wrap that `nuw` would turn into poison, which the header then
/// branches on (immediate UB). `nsw` stays sound under the `hi < TYPE_MAX`
/// precondition whatever the bound signs, so it is always applied.
#[derive(Clone, Copy)]
pub(super) enum InductionNuw {
    /// Both bounds proven non-negative → `nuw` is sound.
    Allowed,
    /// Bounds may be negative → `nsw` only.
    Forbidden,
}

/// One iteration's induction step: the φ value being stepped, the header the
/// back-edge returns to, the loop-metadata hint it carries, and whether the step
/// may carry `nuw`.
#[derive(Clone, Copy)]
pub(super) struct InductionStep<'ctx> {
    pub(super) induction: Value<'ctx>,
    pub(super) header_bb: Block<'ctx>,
    pub(super) vectorize_hint: Option<VectorizeHint>,
    pub(super) nuw: InductionNuw,
}

/// Emits `i = i + 1` with `nsw`, and `nuw` only when `nuw ==
/// InductionNuw::Allowed`.
///
/// `nsw` rests on `hi < TYPE_MAX` of the element type: the post-increment runs
/// once past the last in-range value, so an inclusive range ending at `TYPE_MAX`
/// would overflow there.
///
/// `nuw` follows the range's `RangeSignedness` stamp, as the header compare does.
/// With both flags the instruction has the shape IndVarSimplify matches to widen
/// the induction.
fn build_induction_inc<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    i_int: Int<'ctx>,
    nuw: InductionNuw,
) -> Result<Int<'ctx>, CodegenError> {
    let one = cg.ir().const_exact(i_int.repr(), 1)?;
    let flags = match nuw {
        InductionNuw::Allowed => IntWrapFlags::NSW_NUW,
        InductionNuw::Forbidden => IntWrapFlags::NSW,
    };
    Ok(cg
        .ir()
        .int_arith_flags(FlaggedOp::Add, i_int, one, flags, labels::LL_LOOP_IND_INC)?)
}

/// Emits `next = i + 1` in a dedicated `update_bb` and branches back to
/// `header_bb`. Used only when the body can `continue` to this block; otherwise
/// [`emit_range_increment_in_body_tail`] folds the extra block into the body.
///
/// First closes the body's fall-through edge: body lowering emits no trailing
/// branch, so every body block that did not self-terminate (return / throw) is
/// wired to `update_bb` here.
///
/// Returns the SSA value of `next` (emitted by `emit_latch`), the second
/// incoming edge of the header φ after the preheader's `lo`. The step is
/// hardcoded to 1; other strides would need a new HIR shape.
pub(super) fn emit_range_update<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    update_bb: Block<'ctx>,
    step: InductionStep<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    cg.ir().branch_to(update_bb)?;
    cg.ir().position(update_bb);
    emit_latch(cg, step)
}

/// Emits `next = i + 1` and the unconditional back-edge to `header_bb` in the
/// current block, attaching loop metadata to the latch branch when a vectorize
/// hint is present. Returns the `next` value that feeds the header φ.
fn emit_latch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    step: InductionStep<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let i_int = downcast::expect_int(step.induction, "range induction value is an integer")?;
    let next = build_induction_inc(cg, i_int, step.nuw)?;
    let latch_br = cg.ir().br(step.header_bb)?;
    if let Some(hint) = step.vectorize_hint {
        metadata::attach_loop_metadata(cg, latch_br, hint)?;
    }
    Ok(next.into())
}

/// Increment-folded variant: emits `next = i + 1` at the **tail of the body
/// block** when the loop has no `continue` to service. It saves a block and an
/// unconditional branch per iteration against the `update_bb` path, which
/// matters at `-O0` where simplifycfg does not run.
///
/// Returns `(next_value, increment_bb)`. `increment_bb` is the block the builder
/// ended on after `lower_block`, which is not `body_bb` when the body opened
/// sub-blocks (an `if` whose merge becomes the tail); the caller wires the
/// header φ back-edge against it.
///
/// **Self-terminated body**: it has no fall-through to attach the increment to,
/// yet the header φ expects this predecessor. A fresh unreachable block carries
/// the increment and the back-edge; DCE drops it, and LLVM accepts an
/// unreachable φ predecessor.
pub(super) fn emit_range_increment_in_body_tail<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    body_bb: Block<'ctx>,
    step: InductionStep<'ctx>,
) -> Result<(Value<'ctx>, Block<'ctx>), CodegenError> {
    // The current insert block is the one whose terminator becomes the back-edge.
    let increment_bb = cg.ir().insert_block().unwrap_or(body_bb);

    if cg.current_block_is_terminated() {
        let function = cg.current_function()?;
        let dead_bb = cg.ir().append_in(function, labels::LL_FOR_UPDATE_DEAD);
        cg.ir().position(dead_bb);
        let next = emit_latch(cg, step)?;
        return Ok((next, dead_bb));
    }

    let next = emit_latch(cg, step)?;
    Ok((next, increment_bb))
}
