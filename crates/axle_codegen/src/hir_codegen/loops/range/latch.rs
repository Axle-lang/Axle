//! Induction step and back-edge emission for the range loop.
//!
//! The `for-of` range engine carries its induction as a header φ, so the
//! "close the iteration" work — increment, `!llvm.loop` metadata, branch
//! back to the header — forms a unit of its own, separate from the body
//! lowering that precedes it.

use super::metadata;
use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::expect_int;
use inkwell::values::{BasicValueEnum, IntValue};

/// Whether the induction step may carry the `nuw` (no-unsigned-wrap)
/// flag. Only sound when sema proved both range bounds ≥ 0
/// (`RangeSignedness::BothNonNeg`): a range that can start negative
/// (`for i of -5..5`) steps through `-1 → 0`, i.e. `add (0xFFFF_FFFF),
/// 1`, an unsigned wrap that `nuw` would turn into poison — and the
/// header then branches on that poison (immediate UB). The signed
/// `nsw` flag stays sound under the `hi < TYPE_MAX` precondition
/// regardless of bound sign, so it is applied unconditionally.
#[derive(Clone, Copy)]
pub(super) enum InductionNuw {
    /// Both bounds proven non-negative → `nuw` is sound.
    Allowed,
    /// Bounds may be negative → `nsw` only.
    Forbidden,
}

/// Emit `i = i + 1` on the for-of-range induction with `nsw`, and
/// `nuw` only when `nuw == InductionNuw::Allowed`.
///
/// Range semantics: the effective interval is `[lo, hi)` for an
/// exclusive `lo..hi` and `[lo, hi]` for an inclusive `lo..=hi`.
/// **Precondition for the `nsw` flag**: `hi < TYPE_MAX` of the
/// element type. The post-increment runs once past the last in-range
/// value (`hi` exclusive, or `hi + 1` after the inclusive `hi`); with
/// `hi == TYPE_MAX` on an inclusive range that final `+ 1` would
/// overflow and `nsw` makes the result poison. Sema's `range_check`
/// is the layer that would reject a literal inclusive range reaching
/// the type's max; for non-literal bounds the case is statically
/// undecidable and the precondition is the caller's contract.
/// **`nuw` is gated on `both_bounds_nonneg`**: the comparison predicate
/// (`emit_range_compare`) already drops to signed `SLT`/`SLE` for a
/// range that can start negative, so the increment must match — a
/// `nuw` on `-1 + 1` poisons the phi and the header branch reads
/// poison. inkwell exposes `nsw_add` and `nuw_add` separately; we run
/// `nsw_add` first then patch on `nuw` via `LLVMSetNUW`. When `nuw` is
/// allowed the instruction carries both flags (as clang/rust emit
/// here), which lets IndVarSimplify pick the canonical i64 widening.
fn build_induction_inc<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    i_int: IntValue<'ctx>,
    one: IntValue<'ctx>,
    nuw: InductionNuw,
) -> Result<IntValue<'ctx>, CodegenError> {
    let next = cg
        .mcg
        .builder
        .build_int_nsw_add(i_int, one, labels::LL_LOOP_IND_INC)?;
    if let InductionNuw::Allowed = nuw {
        // SAFETY: `next` is a fresh add instruction we own — inkwell's
        // `build_int_nsw_add` always returns an add — and setting an
        // additional flag is a pure annotation that doesn't change the
        // result type or ABI.
        unsafe {
            use inkwell::llvm_sys::core::LLVMSetNUW;
            use inkwell::values::AsValueRef;
            LLVMSetNUW(next.as_value_ref(), 1);
        }
    }
    Ok(next)
}

/// Update step — emit `next = i + 1` in a dedicated `update_bb` and
/// branch back to `header_bb`. Used only when the body can `continue`
/// to this block; otherwise [`emit_range_increment_in_body_tail`]
/// collapses the extra basic block into the body itself.
///
/// First closes the body's fall-through edge if it's still open — the
/// body lowering does not emit its own trailing branch, so every body
/// BB that didn't self-terminate (return / throw) needs us to wire it
/// to `update_bb` here.
///
/// Returns the SSA value of `next` (emitted by [`emit_latch`]), which
/// becomes the second incoming edge of the header phi (after the
/// preheader's `lo`). Step is hardcoded to 1; non-1 strides would need
/// a new HIR shape.
///
/// # Errors
/// Propagates any IR-emission failure.
pub(super) fn emit_range_update<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    update_bb: inkwell::basic_block::BasicBlock<'ctx>,
    i_value: BasicValueEnum<'ctx>,
    header_bb: inkwell::basic_block::BasicBlock<'ctx>,
    vectorize_hint: Option<axle_common::VectorizeHint>,
    nuw: InductionNuw,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Close the body's fall-through if it's still open — the body
    // lowering does not emit its own trailing branch.
    cg.branch_if_live(update_bb)?;
    cg.ir().position(update_bb);
    emit_latch(cg, i_value, header_bb, vectorize_hint, nuw)
}

/// Emit `next = i + 1` and the unconditional back-edge to `header_bb`
/// in the builder's current block, attaching loop metadata to the
/// latch branch when a vectorize hint is present. Returns the `next`
/// SSA value that feeds the header phi.
fn emit_latch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    i_value: BasicValueEnum<'ctx>,
    header_bb: inkwell::basic_block::BasicBlock<'ctx>,
    vectorize_hint: Option<axle_common::VectorizeHint>,
    nuw: InductionNuw,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i_int = expect_int(i_value, "range induction value is an integer")?;
    let one = i_int.get_type().const_int(1, false);
    let next = build_induction_inc(cg, i_int, one, nuw)?;
    let latch_br = cg.ir().br(header_bb)?;
    if let Some(hint) = vectorize_hint {
        metadata::attach_loop_metadata(cg, latch_br, hint)?;
    }
    Ok(next.into())
}

/// Increment-folded variant — emit `next = i + 1` at the **tail of
/// the body block** when the loop has no `continue` statement to
/// service. Saves a basic block and an unconditional branch per
/// iteration vs the dedicated `update_bb` path; matters at -O0
/// where simplifycfg doesn't run, and stays correct at -O1+ because
/// `simplify-cfg` would have produced the same CFG anyway.
///
/// Returns `(next_value, increment_bb)`. `increment_bb` is whichever
/// block the body builder ended up positioned at after `lower_block`
/// — it may NOT be `body_bb` itself if the body opened sub-blocks
/// (e.g. an `if` whose merge block becomes the new tail). The
/// caller wires the header phi back-edge against `increment_bb`.
///
/// **Self-terminated body** — every path through `body` already
/// terminates (return / throw / break). The body's tail therefore
/// has no fall-through to attach the increment to. We can't simply
/// skip emission either: the header phi was created with two
/// expected predecessors (preheader + back-edge). To keep the IR
/// well-formed, we synthesise a fresh basic block, emit the
/// increment + branch-to-header inside it, and return that block as
/// `increment_bb`. The block is unreachable from the function entry,
/// so it carries no runtime weight; `simplify-cfg` (or LLVM's
/// verifier-internal cleanup at any opt level) drops it. The
/// induction phi remains valid because LLVM accepts unreachable
/// CFG predecessors in phi nodes.
pub(super) fn emit_range_increment_in_body_tail<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    body_bb: inkwell::basic_block::BasicBlock<'ctx>,
    i_value: BasicValueEnum<'ctx>,
    header_bb: inkwell::basic_block::BasicBlock<'ctx>,
    vectorize_hint: Option<axle_common::VectorizeHint>,
    nuw: InductionNuw,
) -> Result<(BasicValueEnum<'ctx>, inkwell::basic_block::BasicBlock<'ctx>), CodegenError> {
    // Body lowering may have moved the builder to a downstream BB
    // (e.g. through an `if` merge). The increment must land on the
    // CURRENT insert block — that's the one whose terminator
    // becomes the loop back-edge.
    let increment_bb = cg.ir().insert_block().unwrap_or(body_bb);

    // Self-terminated body (every path returns / throws / breaks)
    // — no fall-through, no increment to emit. Wire the phi's
    // back-edge to a dummy add at the body's tail anyway: emit it
    // in a fresh, unreachable continuation block so the SSA value
    // is well-formed and the back-edge predecessor exists. LLVM
    // DCE clears the dead block at any opt level above -O0.
    if cg.current_block_is_terminated() {
        let function = cg.current_function()?;
        let dead_bb = cg.ir().append_in(function, labels::LL_FOR_UPDATE_DEAD);
        cg.ir().position(dead_bb);
        let next = emit_latch(cg, i_value, header_bb, vectorize_hint, nuw)?;
        return Ok((next, dead_bb));
    }

    let next = emit_latch(cg, i_value, header_bb, vectorize_hint, nuw)?;
    Ok((next, increment_bb))
}
