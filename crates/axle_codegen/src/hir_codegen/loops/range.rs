//! `for-of` / `for-in` over a [`HirType::Range`] iterable.
//!
//! Specialised loop lowering for the only iterable shape Axle
//! supports today: a `RangeBinary` (`lo..hi` / `lo..=hi`).
//! Synthesises the canonical
//!   `induction = lo; while induction < hi { body; induction += 1; }`
//! pipeline using the [`super::HirLoopBuilder`].

use super::super::dispatch_stmt::lower_block;
use super::super::optimization::metadata::branch_weights::{self, BranchProfile};
use super::super::{LoopContext, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirBlock, HirExpr};
use inkwell::values::{BasicValueEnum, IntValue};

/// Emit `i = i + 1` on the for-of-range induction with both `nsw`
/// and `nuw` flags. Sema guarantees the induction stays in
/// `[lo, hi)` with `hi` typed and finite, so neither signed nor
/// unsigned overflow can occur. inkwell exposes `nsw_add` and
/// `nuw_add` separately; we run `nsw_add` first then patch on
/// `nuw` via `LLVMSetNUW` so the resulting instruction carries
/// both flags. Without `nuw`, IndVarSimplify can't pick the
/// canonical i64 widening — clang/rust emit `add nuw nsw` here too.
fn build_induction_inc<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    i_int: IntValue<'ctx>,
    one: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let next = cg
        .mcg
        .builder
        .build_int_nsw_add(i_int, one, labels::LL_LOOP_IND_INC)?;
    // SAFETY: `next` is a fresh add instruction we own; setting
    // additional flags is a pure annotation that doesn't change
    // result types or ABI. `LLVMSetNUW` on a non-add silently
    // no-ops — but inkwell's `build_int_nsw_add` always returns an
    // add instruction.
    unsafe {
        use inkwell::llvm_sys::core::LLVMSetNUW;
        use inkwell::values::AsValueRef;
        LLVMSetNUW(next.as_value_ref(), 1);
    }
    Ok(next)
}

/// Lower `for x of (lo..hi)` / `for x in (lo..hi)` when the iterable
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
/// 2. Append the basic blocks: always `header` / `body` / `exit`,
///    plus an optional `update` block when the body can `continue`
///    (see [`body_contains_outer_continue`]).
/// 3. Header phi for `i`, bounds compare against `hi` (see
///    [`emit_range_compare`]), branch to body or exit.
/// 4. [`emit_range_body`] — push loop ctx, lower body. Does NOT
///    emit the trailing branch — the increment helpers do.
/// 5. Increment + back-edge:
///    * [`emit_range_update`] when a dedicated `update_bb` exists.
///    * [`emit_range_increment_in_body_tail`] otherwise — folds
///      `i = i + 1` into the body's tail BB.
///
/// Memset / memcpy idiom recognition no longer happens here. Sema's
/// `transforms::array_idioms` pass rewrites the matching `for-of`
/// shapes into [`HirStmtKind::ArrayFill`] / [`HirStmtKind::ArrayCopy`]
/// before codegen runs, and the dispatcher routes those directly to
/// [`super::array_fill`] / [`super::array_copy`].
pub(in crate::hir_codegen) fn for_of_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    pattern: &axle_hir::HirForPattern,
    iterable: &HirExpr,
    elem_ty: &axle_hir::HirType,
    body: &HirBlock,
    vectorize_hint: Option<axle_common::VectorizeHint>,
    body_has_outer_continue: bool,
) -> Result<(), CodegenError> {
    let (local_id, range) = unpack_range_pattern(pattern, iterable)?;
    let ll_elem = cg.mcg.type_mapper.map(elem_ty)?;
    // The sema-stamped `RangeSignedness` already encodes the
    // `lo_is_nonneg && hi_is_nonneg` decision codegen used to compute
    // via `literal_nonneg(...)`. Same with the induction's nonneg
    // flag on `HirLocal::known_nonneg` (audit §G.7).
    let both_bounds_nonneg = matches!(
        range.signedness,
        axle_hir::RangeSignedness::BothNonNeg
    );

    // Sema marks the for-of induction variable `Const` (mutate
    // check, Phase 2.4) — it's bound once per iteration and never
    // written. That lets us skip the alloca + load triple and
    // carry `i` as a phi-driven SSA value through the loop bodies.
    // Same shape mem2reg produces at -O1+.
    let lo_val = cg.lower_expr(&range.lo)?;
    let lo_val = super::super::numeric::coerce_numeric(cg, lo_val, elem_ty)?;
    let preheader_bb = cg
        .mcg
        .builder
        .get_insert_block()
        .ok_or_else(|| internal_err(msg::FOR_OF_RANGE_NO_INSERT_BLOCK))?;

    let function = cg.current_function()?;
    let header_bb = cg
        .context
        .append_basic_block(function, labels::LL_FOR_HEADER);
    let body_bb = cg.context.append_basic_block(function, labels::LL_FOR_BODY);
    // The dedicated update block is **only** appended when the body
    // can `continue` to it. Without an outer `continue`, the
    // increment folds into the tail of `body_bb` and the extra
    // basic block (plus its unconditional branch back to the
    // header) is dead overhead at -O0. The flag arrives precomputed
    // from sema (`analysis::loop_shape::run`), so codegen never has
    // to re-walk the body to make this decision.
    let body_has_continue = body_has_outer_continue;
    let update_bb = if body_has_continue {
        Some(
            cg.context
                .append_basic_block(function, labels::LL_FOR_UPDATE),
        )
    } else {
        None
    };
    let exit_bb = cg.context.append_basic_block(function, labels::LL_FOR_EXIT);

    cg.mcg.builder.build_unconditional_branch(header_bb)?;

    // Header: build the empty phi first so the body sees `i` as a
    // direct SSA value, then emit the bounds compare + branch.
    cg.mcg.builder.position_at_end(header_bb);
    let phi = cg
        .mcg
        .builder
        .build_phi(ll_elem, labels::LL_LOOP_IND_LOAD)?;
    let i_value: BasicValueEnum<'ctx> = phi.as_basic_value();
    cg.state
        .bindings
        .locals
        .insert(local_id.0, super::super::slot::LocalSlot::Direct(i_value));
    // The induction's nonneg-ness is already stamped on
    // `HirLocal.known_nonneg` by sema's `index_signedness`
    // analysis — codegen no longer maintains its own ephemeral
    // `nonneg_locals` set.
    emit_range_compare(
        cg,
        i_value,
        elem_ty,
        &range.hi,
        range.inclusive,
        body_bb,
        exit_bb,
        both_bounds_nonneg,
    )?;

    // `continue` lands on whichever block runs the increment — the
    // dedicated `update_bb` when the body needs it, otherwise the
    // body's own tail (which folds the increment in-place).
    let continue_target = update_bb.unwrap_or(body_bb);
    emit_range_body(cg, body_bb, body, continue_target, exit_bb)?;

    // Two predecessors of the header phi: the preheader (lo seed)
    // and whichever block the increment was emitted in. When the
    // increment was folded into the body tail, that block is the
    // body itself; otherwise it's the dedicated update block.
    let (next_value, increment_bb) = match update_bb {
        Some(ub) => (
            emit_range_update(cg, ub, i_value, header_bb, vectorize_hint)?,
            ub,
        ),
        None => emit_range_increment_in_body_tail(cg, body_bb, i_value, header_bb, vectorize_hint)?,
    };

    // Phi can only be wired once both predecessors exist —
    // preheader already terminates with the unconditional branch
    // above; the increment block just terminated with its own
    // branch back to header.
    phi.add_incoming(&[(&lo_val, preheader_bb), (&next_value, increment_bb)]);

    // The induction variable is out of scope past the loop exit.
    // Surface the binding miss as an internal_err rather than panicking
    // — a future refactor that recycles LocalIds (or skips the bind) gets a
    // diagnostic instead of a release-mode crash.
    if cg.state.bindings.locals.remove(&local_id.0).is_none() {
        return Err(internal_err(msg::FOR_OF_RANGE_INDUCTION_UNBOUND));
    }
    cg.mcg.builder.position_at_end(exit_bb);
    Ok(())
}

// `body_contains_outer_continue` / `stmt_has_outer_continue` were
// retired here — the analysis lives at sema as
// `axle_sema::hir_builder::analysis::loop_shape::run`, and the
// boolean flows in via `for_of_range`'s `body_has_outer_continue`
// parameter.

/// Step 1 — destructure for-of pattern + RangeBinary iterable.
/// Sema must only route a RangeBinary to this lowering, so a
/// non-Range iterable is a sema bug surfaced as Internal.
fn unpack_range_pattern<'a>(
    pattern: &axle_hir::HirForPattern,
    iterable: &'a HirExpr,
) -> Result<(axle_hir::LocalId, &'a axle_hir::HirRangeBinary), CodegenError> {
    use axle_hir::{HirExprKind, HirForPattern};
    let local_id = match pattern {
        HirForPattern::Identifier(id) => *id,
        HirForPattern::Destructure(_) => {
            return Err(internal_err(msg::FOR_OF_RANGE_DESTRUCTURE_UNSUPPORTED));
        }
    };
    let range = match &iterable.kind {
        HirExprKind::RangeBinary(r) => r,
        _ => {
            return Err(internal_err(msg::FOR_OF_RANGE_NOT_RANGEBINARY));
        }
    };
    Ok((local_id, range))
}

// `literal_nonneg` retired — the decision now lives on
// `HirRangeBinary::signedness` (sema's `index_signedness` analysis).

/// Header step — emit `i < hi` (or `i <= hi`) in the current
/// block and branch to `body_bb` / `exit_bb`. The phi for `i` was
/// already created by the caller; we just consume its SSA value.
#[allow(clippy::too_many_arguments)]
fn emit_range_compare<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    i_value: BasicValueEnum<'ctx>,
    elem_ty: &axle_hir::HirType,
    hi_expr: &HirExpr,
    inclusive: bool,
    body_bb: inkwell::basic_block::BasicBlock<'ctx>,
    exit_bb: inkwell::basic_block::BasicBlock<'ctx>,
    both_bounds_nonneg: bool,
) -> Result<(), CodegenError> {
    let hi_val = cg.lower_expr(hi_expr)?;
    let hi_val = super::super::numeric::coerce_numeric(cg, hi_val, elem_ty)?;
    let pred = match (inclusive, both_bounds_nonneg) {
        (true, true) => inkwell::IntPredicate::ULE,
        (true, false) => inkwell::IntPredicate::SLE,
        (false, true) => inkwell::IntPredicate::ULT,
        (false, false) => inkwell::IntPredicate::SLT,
    };
    let cond = cg.mcg.builder.build_int_compare(
        pred,
        i_value.into_int_value(),
        hi_val.into_int_value(),
        labels::LL_LOOP_IND_CMP,
    )?;
    let br = cg
        .mcg
        .builder
        .build_conditional_branch(cond, body_bb, exit_bb)?;
    branch_weights::attach(cg.context, br, BranchProfile::LoopContinuation);
    Ok(())
}

/// Step 5 — body BB: push the loop context (so `break`/`continue`
/// land on the right BBs), lower the body. Does **not** emit the
/// trailing branch on its own — the caller decides whether the
/// body's tail flows into a dedicated update block or carries the
/// increment in-place (see [`emit_range_increment_in_body_tail`]).
///
/// `continue_target` is whichever block runs the increment for this
/// iteration, so a `continue` statement inside `body` jumps there.
fn emit_range_body<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    body_bb: inkwell::basic_block::BasicBlock<'ctx>,
    body: &HirBlock,
    continue_target: inkwell::basic_block::BasicBlock<'ctx>,
    exit_bb: inkwell::basic_block::BasicBlock<'ctx>,
) -> Result<(), CodegenError> {
    cg.mcg.builder.position_at_end(body_bb);
    let cleanup_depth = cg.current_cleanup_depth();
    let defer_depth = cg.current_defer_depth();
    let ffi_string_depth = cg.state.scopes.owned_ffi_strings.len();
    cg.state.scopes.loop_stack.push(LoopContext {
        continue_block: continue_target,
        break_block: exit_bb,
        cleanup_depth,
        defer_depth,
        ffi_string_depth,
        // For-of / for-in over ranges don't go through `HirLoopBuilder` ;
        // the `arena_per_iteration` flag on `HirForOfStmt` /
        // `HirForInStmt` is not yet wired into this lower path. When
        // it lands, mirror the `mod.rs::HirLoopBuilder::build` shape
        // (emit_arena_mark before lowering, reset on exit edges).
        arena_mark: None,
    });
    lower_block(cg, body)?;
    cg.state.scopes.loop_stack.pop();
    Ok(())
}

/// Update step — emit `next = i + 1` in a dedicated `update_bb`
/// and branch back to `header_bb`. Used only when the body can
/// `continue` to this block; otherwise the in-body-tail variant
/// (see [`emit_range_increment_in_body_tail`]) collapses the extra
/// basic block into the body itself.
///
/// First closes the body's fall-through edge if it's still open —
/// the body lowering no longer emits its own trailing branch, so
/// every body BB that didn't self-terminate (return / throw) needs
/// us to wire it to `update_bb` here.
///
/// Returns the SSA value of `next`, which becomes the second
/// incoming edge of the header phi (after the preheader's `lo`).
/// Step is hardcoded to 1; non-1 strides would need a new HIR shape.
///
/// The increment is emitted as an `nsw` (no-signed-wrap) add: a
/// `for of lo..hi` over signed-int bounds is sema-checked to use
/// the natural signed comparison `< hi`, so the induction value
/// reaches `hi` (which is `i32`-representable by construction)
/// strictly without wrapping. Tagging the add `nsw` lets LLVM's
/// SCEV reason about the loop trip count tightly enough to enable
/// LICM, loop-rotate and the vectorisers — at -O2/-O3 this is the
/// difference between a scalar inner loop and an AVX-vectorised one.
fn emit_range_update<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    update_bb: inkwell::basic_block::BasicBlock<'ctx>,
    i_value: BasicValueEnum<'ctx>,
    header_bb: inkwell::basic_block::BasicBlock<'ctx>,
    vectorize_hint: Option<axle_common::VectorizeHint>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Close the body's fall-through if it's still open — the body
    // lowering no longer emits its own trailing branch.
    cg.branch_if_live(update_bb)?;
    cg.mcg.builder.position_at_end(update_bb);
    let i_int = i_value.into_int_value();
    let one = i_int.get_type().const_int(1, false);
    let next = build_induction_inc(cg, i_int, one)?;
    let latch_br = cg.mcg.builder.build_unconditional_branch(header_bb)?;
    if let Some(hint) = vectorize_hint {
        super::metadata::attach_loop_metadata(cg, latch_br, hint)?;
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
fn emit_range_increment_in_body_tail<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    body_bb: inkwell::basic_block::BasicBlock<'ctx>,
    i_value: BasicValueEnum<'ctx>,
    header_bb: inkwell::basic_block::BasicBlock<'ctx>,
    vectorize_hint: Option<axle_common::VectorizeHint>,
) -> Result<(BasicValueEnum<'ctx>, inkwell::basic_block::BasicBlock<'ctx>), CodegenError> {
    // Body lowering may have moved the builder to a downstream BB
    // (e.g. through an `if` merge). The increment must land on the
    // CURRENT insert block — that's the one whose terminator
    // becomes the loop back-edge.
    let increment_bb = cg.mcg.builder.get_insert_block().unwrap_or(body_bb);

    // Self-terminated body (every path returns / throws / breaks)
    // — no fall-through, no increment to emit. Wire the phi's
    // back-edge to a dummy add at the body's tail anyway: emit it
    // in a fresh, unreachable continuation block so the SSA value
    // is well-formed and the back-edge predecessor exists. LLVM
    // DCE clears the dead block at any opt level above -O0.
    if cg.current_block_is_terminated() {
        let function = cg.current_function()?;
        let dead_bb = cg
            .context
            .append_basic_block(function, labels::LL_FOR_UPDATE_DEAD);
        cg.mcg.builder.position_at_end(dead_bb);
        let i_int = i_value.into_int_value();
        let one = i_int.get_type().const_int(1, false);
        let next = build_induction_inc(cg, i_int, one)?;
        let latch_br = cg.mcg.builder.build_unconditional_branch(header_bb)?;
        if let Some(hint) = vectorize_hint {
            super::metadata::attach_loop_metadata(cg, latch_br, hint)?;
        }
        return Ok((next.into(), dead_bb));
    }

    let i_int = i_value.into_int_value();
    let one = i_int.get_type().const_int(1, false);
    let next = build_induction_inc(cg, i_int, one)?;
    let latch_br = cg.mcg.builder.build_unconditional_branch(header_bb)?;
    if let Some(hint) = vectorize_hint {
        super::metadata::attach_loop_metadata(cg, latch_br, hint)?;
    }
    Ok((next.into(), increment_bb))
}
