//! `for-of` / `for-in` over a [`HirType::Range`] iterable.
//!
//! Specialised loop lowering for the only iterable shape Axle
//! supports today: a `RangeBinary` (`lo..hi` / `lo..=hi`).
//! Synthesises the canonical
//!   `induction = lo; while induction < hi { body; induction += 1; }`
//! pipeline directly, carrying the induction as a header φ rather than
//! an alloca — which is why it builds its own blocks instead of riding
//! [`super::HirLoopBuilder`]. It honours the same sema-stamped loop
//! payload, `HirLoopMeta::arena_per_iteration` included.

use super::metadata;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::dispatch_stmt::lower_block;
use crate::hir_codegen::slot::LocalSlot;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::{HirBlock, HirExpr};
use inkwell::values::BasicValueEnum;

mod compare;
mod latch;
use compare::{emit_range_compare, unpack_range_pattern, RangeCompare};
use latch::{emit_range_increment_in_body_tail, emit_range_update, InductionNuw};

/// Everything [`for_of_range`] needs, every field read off the
/// sema-stamped `HirForOfStmt` — this engine derives none of them.
///
/// The two `bool`s travel together through the lowering and would be
/// indistinguishable as adjacent positional arguments, so they are
/// named here rather than at each call (CONV-014/015).
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct RangeLoopPlan<'h> {
    /// Induction binding — `for i of lo..hi`.
    pub(in crate::hir_codegen) pattern: &'h axle_hir::HirForPattern,
    /// The `Range` expression the pattern iterates.
    pub(in crate::hir_codegen) iterable: &'h HirExpr,
    /// Element type of the range; sema guarantees an integer here.
    pub(in crate::hir_codegen) elem_ty: &'h axle_hir::HirType,
    /// Loop body.
    pub(in crate::hir_codegen) body: &'h HirBlock,
    /// `@vectorize` / `@unroll` decision, already folded by sema.
    pub(in crate::hir_codegen) vectorize_hint: Option<axle_common::VectorizeHint>,
    /// `HirForOfStmt::has_outer_continue` — picks the dedicated
    /// `update_bb` shape over folding the increment into the body tail.
    pub(in crate::hir_codegen) body_has_outer_continue: bool,
    /// `HirLoopMeta::arena_per_iteration` — wrap each iteration between
    /// `axle_arena_mark` and `axle_arena_reset_to_mark`, bounding peak
    /// arena footprint by one iteration instead of the whole loop.
    pub(in crate::hir_codegen) arena_per_iteration: bool,
    /// `HirForOfStmt::bounds_prechecks` — arrays whose `.length` is
    /// asserted `>= hi` once in the preheader so their `arr[i]` guards are
    /// elided in the body (`hir_analyses::loop_bounds_hoist`).
    pub(in crate::hir_codegen) bounds_prechecks: &'h [axle_hir::HirBoundsPrecheck],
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
/// Memset / memcpy idiom recognition happens in sema, not here:
/// `transforms::array_idioms` rewrites the matching `for-of` shapes
/// into [`HirStmtKind::ArrayFill`] / [`HirStmtKind::ArrayCopy`] before
/// codegen runs, and the dispatcher routes those directly to
/// [`super::array_fill`] / [`super::array_copy`].
///
/// # Errors
/// Propagates any IR-emission failure, and surfaces an `internal_err`
/// when sema routed a non-integer range or an unbound induction local
/// here.
pub(in crate::hir_codegen) fn for_of_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    plan: &RangeLoopPlan<'_>,
) -> Result<(), CodegenError> {
    let RangeLoopPlan {
        pattern,
        iterable,
        elem_ty,
        body,
        vectorize_hint,
        body_has_outer_continue,
        arena_per_iteration,
        bounds_prechecks,
    } = *plan;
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
    // The induction step mirrors the comparison predicate's signedness:
    // `nuw` is sound only when both bounds are proven ≥ 0. A range that
    // can start negative steps through `-1 → 0` and a `nuw` add there
    // poisons the phi (and the header branches on that poison — UB).
    let induction_nuw = if both_bounds_nonneg {
        InductionNuw::Allowed
    } else {
        InductionNuw::Forbidden
    };

    // Sema marks the for-of induction variable `Const` (mutate
    // check, Phase 2.4) — it's bound once per iteration and never
    // written. That lets us skip the alloca + load triple and
    // carry `i` as a phi-driven SSA value through the loop bodies.
    // Same shape mem2reg produces at -O1+.
    let lo_val = cg.lower_expr(&range.lo)?;
    let lo_val = crate::hir_codegen::numeric::coerce_numeric(cg, lo_val, elem_ty)?;
    // Hoisted bounds checks — one `hi <= arr.length` trap per array before
    // the loop, so its per-iteration guards are `Elided` (stamped by
    // `hir_analyses::loop_bounds_hoist`). Emitted here, in the preheader,
    // before `preheader_bb` is captured: each guard lands the fall-through
    // on a fresh `ok` block, and that final block becomes the phi's
    // preheader predecessor below (`lo_val` dominates it).
    emit_bounds_prechecks(cg, bounds_prechecks, &range.hi)?;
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
    emit_range_body(
        cg,
        RangeBodySites {
            body_bb,
            continue_target,
            exit_bb,
        },
        body,
        arena_per_iteration,
    )?;

    // Two predecessors of the header phi: the preheader (lo seed)
    // and whichever block the increment was emitted in. When the
    // increment was folded into the body tail, that block is the
    // body itself; otherwise it's the dedicated update block.
    let (next_value, increment_bb) = match update_bb {
        Some(ub) => (
            emit_range_update(cg, ub, i_value, header_bb, vectorize_hint, induction_nuw)?,
            ub,
        ),
        None => emit_range_increment_in_body_tail(
            cg,
            body_bb,
            i_value,
            header_bb,
            vectorize_hint,
            induction_nuw,
        )?,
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

/// Emit the hoisted preheader bounds prechecks: for each stamped array,
/// `if (hi > arr.length) axle_panic_oob(hi, length)`. The loop's exclusive
/// upper bound `hi` covers every index `i < hi`, so proving `hi <= length`
/// once makes each `arr[i]` in-bounds — the per-iteration guards were
/// already flipped to `Elided` by `hir_analyses::loop_bounds_hoist`.
///
/// A **signed** compare is deliberate: an empty range (`hi <= 0`) accesses
/// nothing and must not trap, and `hi <= length` (length `>= 0`) leaves it
/// unguarded. Each guard positions the builder on its `ok` block, so the
/// last one is where the preheader branch to the header is emitted.
fn emit_bounds_prechecks<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    prechecks: &[axle_hir::HirBoundsPrecheck],
    hi_expr: &HirExpr,
) -> Result<(), CodegenError> {
    use axle_codegen_kernel::expect_int;
    use inkwell::IntPredicate;
    for pc in prechecks {
        let hi_val = cg.lower_expr(hi_expr)?;
        let hi_i64 =
            crate::hir_codegen::numeric::coerce_numeric(cg, hi_val, &axle_hir::HirType::I64)?;
        let hi_i64 = expect_int(hi_i64, "loop upper bound is an integer")?;
        let len_val = crate::hir_codegen::mem::array_len(cg, &pc.receiver)?;
        let len_i64 = expect_int(len_val, "array length is an integer")?;
        let bad = cg.ir().int_compare(
            IntPredicate::SGT,
            hi_i64,
            len_i64,
            labels::LL_IDX_BOUNDS_CMP,
        )?;
        crate::hir_codegen::runtime_call::emit_oob_guard(
            cg,
            bad,
            hi_i64,
            len_i64,
            labels::LL_IDX_BOUNDS_PANIC,
            labels::LL_IDX_BOUNDS_OK,
            labels::LL_IDX_BOUNDS_CALL,
        )?;
    }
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
/// The three basic blocks [`emit_range_body`] wires the body between.
struct RangeBodySites<'ctx> {
    body_bb: inkwell::basic_block::BasicBlock<'ctx>,
    continue_target: inkwell::basic_block::BasicBlock<'ctx>,
    exit_bb: inkwell::basic_block::BasicBlock<'ctx>,
}

fn emit_range_body<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sites: RangeBodySites<'ctx>,
    body: &HirBlock,
    arena_per_iteration: bool,
) -> Result<(), CodegenError> {
    cg.ir().position(sites.body_bb);
    // Snapshot the bump position at the top of the iteration so the
    // rewind below reclaims exactly this iteration's allocations. Sema's
    // `loop_arena_scope` only stamps the flag once it has proved no arena
    // value outlives the iteration.
    let arena_mark = if arena_per_iteration {
        Some(crate::hir_codegen::alloc::arena_inline::emit_arena_mark(
            cg,
        )?)
    } else {
        None
    };
    // The mark rides the loop context so `break` / `continue` rewind on
    // their own edges too (`stmt::break_continue`).
    let ffi_string_depth = cg.push_loop_context(sites.continue_target, sites.exit_bb, arena_mark);
    lower_block(cg, body)?;
    // Free this iteration's owned FFI strings before the back-edge, as
    // break / continue do — else the slot is overwritten next iteration
    // without a free. Only non-escaping strings register here
    // (`ffi_string_ownership` drops the flag for one handed to a retaining
    // method); the freed slot is nulled, so the exit sweep never re-frees.
    //
    // A self-terminated body (every path returns / throws / breaks) needs
    // neither: those edges carry their own rewind.
    if !cg.current_block_is_terminated() {
        cg.emit_owned_ffi_string_frees_above_depth(ffi_string_depth)?;
        // Before the increment and the back-edge, mirroring
        // `HirLoopBuilder::build`. The increment helpers run after this
        // and close the fall-through.
        if let Some(mark) = arena_mark {
            crate::hir_codegen::alloc::arena_inline::emit_arena_reset_to_mark(cg, mark)?;
        }
    }
    cg.state.scopes.loop_stack.pop();
    Ok(())
}
