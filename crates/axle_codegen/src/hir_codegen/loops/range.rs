//! `for-of` / `for-in` over a [`HirType::Range`] iterable.
//!
//! Specialised loop lowering for the only iterable shape Axle
//! supports today: a `RangeBinary` (`lo..hi` / `lo..=hi`).
//! Synthesises the canonical
//!   `induction = lo; while induction < hi { body; induction += 1; }`
//! pipeline using the [`super::HirLoopBuilder`].

use super::metadata;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::dispatch_stmt::lower_block;
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::hir_codegen::slot::LocalSlot;
use crate::hir_codegen::{LoopContext, ProgramCodegen};
use crate::labels;
use axle_codegen_kernel::expect_int;
use axle_hir::{HirBlock, HirExpr};
use inkwell::values::{BasicValueEnum, IntValue};

/// Emit `i = i + 1` on the for-of-range induction with both `nsw`
/// and `nuw` flags.
///
/// Range semantics: the effective interval is `[lo, hi)` for an
/// exclusive `lo..hi` and `[lo, hi]` for an inclusive `lo..=hi`.
/// **Precondition for the overflow flags**: `hi < TYPE_MAX` of the
/// element type. The post-increment runs once past the last in-range
/// value (`hi` exclusive, or `hi + 1` after the inclusive `hi`); with
/// `hi == TYPE_MAX` on an inclusive range that final `+ 1` would
/// overflow and `nsw nuw` makes the result poison. Sema's
/// `range_check` is the layer that would reject a literal inclusive
/// range reaching the type's max; for non-literal bounds the case is
/// statically undecidable and the precondition is the caller's
/// contract. inkwell exposes `nsw_add` and `nuw_add` separately; we
/// run `nsw_add` first then patch on `nuw` via `LLVMSetNUW` so the
/// resulting instruction carries both flags. Without `nuw`,
/// IndVarSimplify can't pick the canonical i64 widening — clang/rust
/// emit `add nuw nsw` here too.
fn build_induction_inc<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    i_int: IntValue<'ctx>,
    one: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let next = cg
        .mcg
        .builder
        .build_int_nsw_add(i_int, one, labels::LL_LOOP_IND_INC)?;
    // SAFETY: `next` is a fresh add instruction we own — inkwell's
    // `build_int_nsw_add` always returns an add — and setting an
    // additional flag is a pure annotation that doesn't change the
    // result type or ABI.
    unsafe {
        use inkwell::llvm_sys::core::LLVMSetNUW;
        use inkwell::values::AsValueRef;
        LLVMSetNUW(next.as_value_ref(), 1);
    }
    Ok(next)
}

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
/// Memset / memcpy idiom recognition happens in sema, not here:
/// `transforms::array_idioms` rewrites the matching `for-of` shapes
/// into [`HirStmtKind::ArrayFill`] / [`HirStmtKind::ArrayCopy`] before
/// codegen runs, and the dispatcher routes those directly to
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
    // The induction phi steps by 1 and is compared / incremented as an
    // integer (`into_int_value` below). A non-integer element type (a
    // floating-point range) has no valid lowering here; sema's
    // `hir_checks::range_check` rejects it with E0518, so reaching this
    // point with a non-integer element is an internal invariant breach —
    // surface it as `internal_err` rather than letting `into_int_value`
    // panic.
    if !elem_ty.is_integer() {
        return Err(internal_err(msg::FOR_OF_RANGE_ELEM_NOT_INTEGER));
    }
    let ll_elem = cg.mcg.type_mapper.map(elem_ty)?;
    // The witness read here is `range.signedness`: sema's
    // `index_signedness` analysis stamps `RangeSignedness::BothNonNeg`
    // only when both `lo` and `hi` are provably ≥ 0, which is exactly
    // when the unsigned loop predicate (`ULT`/`ULE`) is sound.
    let both_bounds_nonneg = matches!(range.signedness, axle_hir::RangeSignedness::BothNonNeg);

    // Sema marks the for-of induction variable `Const` (mutate
    // check, Phase 2.4) — it's bound once per iteration and never
    // written. That lets us skip the alloca + load triple and
    // carry `i` as a phi-driven SSA value through the loop bodies.
    // Same shape mem2reg produces at -O1+.
    let lo_val = cg.lower_expr(&range.lo)?;
    let lo_val = crate::hir_codegen::numeric::coerce_numeric(cg, lo_val, elem_ty)?;
    let preheader_bb = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::FOR_OF_RANGE_NO_INSERT_BLOCK))?;

    let function = cg.current_function()?;
    let header_bb = cg.ir().append_in(function, labels::LL_FOR_HEADER);
    let body_bb = cg.ir().append_in(function, labels::LL_FOR_BODY);
    // The dedicated update block is **only** appended when the body
    // can `continue` to it. Without an outer `continue`, the
    // increment folds into the tail of `body_bb` and the extra
    // basic block (plus its unconditional branch back to the
    // header) is dead overhead at -O0. The flag arrives precomputed
    // from sema (`analysis::loop_shape::run`), so codegen never has
    // to re-walk the body to make this decision.
    let update_bb = if body_has_outer_continue {
        Some(cg.ir().append_in(function, labels::LL_FOR_UPDATE))
    } else {
        None
    };
    let exit_bb = cg.ir().append_in(function, labels::LL_FOR_EXIT);

    cg.ir().br(header_bb)?;

    // Header: build the empty phi first so the body sees `i` as a
    // direct SSA value, then emit the bounds compare + branch.
    cg.ir().position(header_bb);
    let mut phi = cg.ir().phi_seal(ll_elem, labels::LL_LOOP_IND_LOAD)?;
    // The induction value is read by the body before the back-edge incoming
    // exists — `PhiSeal::value` serves that; the edges are added at the latch
    // below and `seal` then verifies the φ is non-empty.
    let i_value: BasicValueEnum<'ctx> = phi.value();
    cg.state
        .bindings
        .locals
        .insert(local_id.0, LocalSlot::Direct(i_value));
    // The loop predicate's signedness rides `both_bounds_nonneg`,
    // derived from the sema-stamped `range.signedness`; codegen keeps
    // no ephemeral state and re-derives nothing.
    emit_range_compare(
        cg,
        RangeCompare {
            i_value,
            elem_ty,
            hi_expr: &range.hi,
            inclusive: range.inclusive,
            body_bb,
            exit_bb,
            both_bounds_nonneg,
        },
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
    phi.add_incoming(&lo_val, preheader_bb)
        .add_incoming(&next_value, increment_bb);
    // Enforce the non-empty-φ invariant; the joined value was already taken
    // as `i_value` above (the loop body reads it before this back-edge wiring).
    phi.seal()?;

    // The induction variable is out of scope past the loop exit.
    // Surface a missing binding as an internal_err rather than panicking
    // — a LocalId that was never bound (or already removed) gets a
    // diagnostic instead of a release-mode crash.
    if cg.state.bindings.locals.remove(&local_id.0).is_none() {
        return Err(internal_err(msg::FOR_OF_RANGE_INDUCTION_UNBOUND));
    }
    cg.ir().position(exit_bb);
    Ok(())
}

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

/// Header step — emit `i < hi` (or `i <= hi`) in the current
/// block and branch to `body_bb` / `exit_bb`. The phi for `i` was
/// already created by the caller; we just consume its SSA value.
/// The shape of a range-loop bounds test: the induction value, the
/// element type, the upper bound, the two target blocks, and the two
/// flags (inclusivity + signedness) that pick the LLVM predicate.
/// Grouped so the seven shape parameters travel as one named unit.
struct RangeCompare<'ctx, 'a> {
    i_value: BasicValueEnum<'ctx>,
    elem_ty: &'a axle_hir::HirType,
    hi_expr: &'a HirExpr,
    inclusive: bool,
    body_bb: inkwell::basic_block::BasicBlock<'ctx>,
    exit_bb: inkwell::basic_block::BasicBlock<'ctx>,
    both_bounds_nonneg: bool,
}

fn emit_range_compare<'ctx, 'hir, 'a>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cmp: RangeCompare<'ctx, 'a>,
) -> Result<(), CodegenError> {
    let hi_val = cg.lower_expr(cmp.hi_expr)?;
    let hi_val = crate::hir_codegen::numeric::coerce_numeric(cg, hi_val, cmp.elem_ty)?;
    let pred = match (cmp.inclusive, cmp.both_bounds_nonneg) {
        (true, true) => inkwell::IntPredicate::ULE,
        (true, false) => inkwell::IntPredicate::SLE,
        (false, true) => inkwell::IntPredicate::ULT,
        (false, false) => inkwell::IntPredicate::SLT,
    };
    let cond = cg.ir().int_compare(
        pred,
        expect_int(cmp.i_value, "range induction value is an integer")?,
        expect_int(hi_val, "range upper bound is an integer")?,
        labels::LL_LOOP_IND_CMP,
    )?;
    let br = cg.ir().cond_br(cond, cmp.body_bb, cmp.exit_bb)?;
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
    cg.ir().position(body_bb);
    let cleanup_depth = cg.current_cleanup_depth();
    let defer_depth = cg.current_defer_depth();
    let ffi_string_depth = cg.state.scopes.owned_ffi_strings.len();
    let finally_depth = cg.current_finally_depth();
    cg.state.scopes.loop_stack.push(LoopContext {
        continue_block: continue_target,
        break_block: exit_bb,
        cleanup_depth,
        defer_depth,
        ffi_string_depth,
        finally_depth,
        // Range-driven for-of / for-in lower outside `HirLoopBuilder`
        // and carry no per-iteration arena mark. Sema's
        // `loop_arena_scope` keeps `arena_per_iteration = false` on
        // `ForOf` precisely because this lowering can't honour it, so
        // `None` here matches the stamped flag rather than dropping a
        // promised reset. Per-iteration reset would mirror
        // `HirLoopBuilder::build` (emit_arena_mark before the body,
        // reset on every exit edge).
        arena_mark: None,
    });
    lower_block(cg, body)?;
    // Free this iteration's owned FFI strings before the back-edge, as
    // break / continue do — else the slot is overwritten next iteration
    // without a free. Only non-escaping strings register here
    // (`ffi_string_ownership` drops the flag for one handed to a retaining
    // method); the freed slot is nulled, so the exit sweep never re-frees.
    if !cg.current_block_is_terminated() {
        cg.emit_owned_ffi_string_frees_above_depth(ffi_string_depth)?;
    }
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
/// the body lowering does not emit its own trailing branch, so every
/// body BB that didn't self-terminate (return / throw) needs us to
/// wire it to `update_bb` here.
///
/// Returns the SSA value of `next` (emitted by [`emit_latch`]), which
/// becomes the second incoming edge of the header phi (after the
/// preheader's `lo`). Step is hardcoded to 1; non-1 strides would
/// need a new HIR shape.
fn emit_range_update<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    update_bb: inkwell::basic_block::BasicBlock<'ctx>,
    i_value: BasicValueEnum<'ctx>,
    header_bb: inkwell::basic_block::BasicBlock<'ctx>,
    vectorize_hint: Option<axle_common::VectorizeHint>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Close the body's fall-through if it's still open — the body
    // lowering does not emit its own trailing branch.
    cg.branch_if_live(update_bb)?;
    cg.ir().position(update_bb);
    emit_latch(cg, i_value, header_bb, vectorize_hint)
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
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i_int = expect_int(i_value, "range induction value is an integer")?;
    let one = i_int.get_type().const_int(1, false);
    let next = build_induction_inc(cg, i_int, one)?;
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
        let next = emit_latch(cg, i_value, header_bb, vectorize_hint)?;
        return Ok((next, dead_bb));
    }

    let next = emit_latch(cg, i_value, header_bb, vectorize_hint)?;
    Ok((next, increment_bb))
}
