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
use inkwell::basic_block::BasicBlock;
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
    /// `HirLoopMeta::arena_finalizers_per_iteration` — implied by the flag
    /// above, and carried apart from it because the pair of calls it emits
    /// lands in the hot loop.
    pub(in crate::hir_codegen) arena_finalizers_per_iteration: bool,
    /// `HirForOfStmt::bounds_prechecks` — arrays whose `.length` is
    /// asserted `>= hi` once in the preheader so their `arr[i]` guards are
    /// elided in the body (`hir_analyses::loop_bounds_hoist`).
    pub(in crate::hir_codegen) bounds_prechecks: &'h [axle_hir::HirBoundsPrecheck],
    /// `HirLoopMeta::trip_count` — the bound sema proved on this loop's
    /// iteration count, which the header's back-edge `!prof` weight is a
    /// function of (`hir_analyses::trip_count`). The literal bounds are
    /// right here in `iterable`, and codegen still does not read them:
    /// deriving the count at this site is exactly the drift CONV-001
    /// forbids.
    pub(in crate::hir_codegen) trip_count: axle_hir::HirTripCount,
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
/// Memset / memcpy / memmove idiom recognition happens in sema, not
/// here: `transforms::array_idioms` rewrites the matching `for-of`
/// shapes into [`HirStmtKind::ArrayFill`] / [`HirStmtKind::ArrayCopy`] /
/// [`HirStmtKind::ArrayMove`] before codegen runs, and the dispatcher
/// routes those directly to [`super::array_fill`] / [`super::array_copy`].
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
        arena_finalizers_per_iteration,
        bounds_prechecks,
        trip_count,
    } = *plan;
    let (local_id, range) = unpack_range_pattern(pattern, iterable)?;

    // The induction φ steps by 1 and is compared and incremented as an
    // integer. A floating-point range has no valid lowering here; sema's
    // `hir_checks::range_check` rejects it with E0518, so reaching this point
    // with a non-integer element is an invariant breach — surfaced as a typed
    // error rather than left to panic inside `into_int_value`.
    if !elem_ty.is_integer() {
        return Err(internal_err(msg::FOR_OF_RANGE_ELEM_NOT_INTEGER));
    }
    let ll_elem = cg.mcg.type_mapper.map(elem_ty)?;
    let order = RangeOrder::of(range);

    let (lo_val, preheader_bb) = seed_preheader(cg, range, elem_ty, bounds_prechecks)?;
    let blocks = RangeBlocks::open(cg, body_has_outer_continue)?;
    cg.ir().br(blocks.header)?;

    // Header: the φ is built empty first, so the body reads `i` as a direct
    // SSA value before the back-edge incoming exists; the edges are added at
    // the latch below.
    cg.ir().position(blocks.header);
    let mut phi = cg.ir().phi_seal(ll_elem, labels::LL_LOOP_IND_LOAD)?;
    let i_value: BasicValueEnum<'ctx> = phi.value();
    cg.state
        .bindings
        .locals
        .insert(local_id.0, LocalSlot::Direct(i_value));

    emit_range_compare(
        cg,
        RangeCompare {
            i_value,
            elem_ty,
            hi_expr: &range.hi,
            inclusive: range.inclusive,
            body_bb: blocks.body,
            exit_bb: blocks.exit,
            both_bounds_nonneg: order.unsigned(),
            trip_count,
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
        body,
        arena_per_iteration,
        arena_finalizers_per_iteration,
    )?;

    let (next_value, increment_bb) =
        emit_increment(cg, &blocks, i_value, vectorize_hint, order.induction_nuw())?;

    // Both predecessors terminate by this point — the preheader with its
    // branch into the header, the increment block with its back-edge — which
    // is the condition for wiring the φ at all.
    phi.add_incoming(&lo_val, preheader_bb)
        .add_incoming(&next_value, increment_bb);
    close_induction(cg, phi, local_id)?;
    cg.ir().position(blocks.exit);
    Ok(())
}

/// Whether the loop's bounds let it be walked unsigned.
///
/// One fact, read once off sema's stamp, that decides two things: the header's
/// comparison predicate and whether the induction step may carry `nuw`. They
/// are the same question — a range that can start negative steps through
/// `-1 → 0`, where a `nuw` add poisons the φ and the header then branches on
/// that poison, which is UB.
#[derive(Clone, Copy)]
enum RangeOrder {
    /// Sema's `index_signedness` proved both `lo` and `hi` are ≥ 0.
    BothNonNeg,
    /// One of them may be negative.
    MaySignExtend,
}

impl RangeOrder {
    fn of(range: &axle_hir::HirRangeBinary) -> Self {
        match range.signedness {
            axle_hir::RangeSignedness::BothNonNeg => Self::BothNonNeg,
            _ => Self::MaySignExtend,
        }
    }

    /// `true` when the unsigned predicate (`ULT` / `ULE`) is sound.
    fn unsigned(self) -> bool {
        matches!(self, Self::BothNonNeg)
    }

    fn induction_nuw(self) -> InductionNuw {
        match self {
            Self::BothNonNeg => InductionNuw::Allowed,
            Self::MaySignExtend => InductionNuw::Forbidden,
        }
    }
}

/// The blocks a range loop runs through.
struct RangeBlocks<'ctx> {
    header: BasicBlock<'ctx>,
    body: BasicBlock<'ctx>,
    /// Present only when the body can `continue` to it — see [`Self::open`].
    update: Option<BasicBlock<'ctx>>,
    exit: BasicBlock<'ctx>,
}

impl<'ctx> RangeBlocks<'ctx> {
    /// Append them.
    ///
    /// The dedicated update block is appended **only** when the body can
    /// `continue` to it. Without an outer `continue` the increment folds into
    /// the body's tail, and the extra block plus its branch back to the header
    /// is dead weight at `-O0`. The flag arrives stamped by sema's
    /// `analysis::loop_shape::run`, so codegen never re-walks the body to
    /// decide it.
    fn open(
        cg: &ProgramCodegen<'ctx, '_>,
        body_has_outer_continue: bool,
    ) -> Result<Self, CodegenError> {
        let function = cg.current_function()?;
        Ok(Self {
            header: cg.ir().append_in(function, labels::LL_FOR_HEADER),
            body: cg.ir().append_in(function, labels::LL_FOR_BODY),
            update: body_has_outer_continue
                .then(|| cg.ir().append_in(function, labels::LL_FOR_UPDATE)),
            exit: cg.ir().append_in(function, labels::LL_FOR_EXIT),
        })
    }

    /// Where a `continue` lands: the update block when there is one, else the
    /// body's own tail.
    fn continue_target(&self) -> BasicBlock<'ctx> {
        self.update.unwrap_or(self.body)
    }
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
    range: &axle_hir::HirRangeBinary,
    elem_ty: &axle_hir::HirType,
    bounds_prechecks: &[axle_hir::HirBoundsPrecheck],
) -> Result<(BasicValueEnum<'ctx>, BasicBlock<'ctx>), CodegenError> {
    // Sema marks the for-of induction variable `Const` — bound once per
    // iteration, never written — which is what lets `i` be carried as a
    // φ-driven SSA value rather than an alloca, the shape `mem2reg` would
    // produce at `-O1`.
    let lo_val = cg.lower_expr(&range.lo)?;
    let lo_val = crate::hir_codegen::numeric::coerce_numeric(cg, lo_val, elem_ty)?;

    super::precheck::emit_bounds_prechecks(cg, bounds_prechecks)?;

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
    i_value: BasicValueEnum<'ctx>,
    vectorize_hint: Option<axle_common::VectorizeHint>,
    induction_nuw: InductionNuw,
) -> Result<(BasicValueEnum<'ctx>, BasicBlock<'ctx>), CodegenError> {
    match blocks.update {
        Some(update) => Ok((
            emit_range_update(
                cg,
                update,
                i_value,
                blocks.header,
                vectorize_hint,
                induction_nuw,
            )?,
            update,
        )),
        None => emit_range_increment_in_body_tail(
            cg,
            blocks.body,
            i_value,
            blocks.header,
            vectorize_hint,
            induction_nuw,
        ),
    }
}

/// Seal the φ and drop the induction binding, which is out of scope past the
/// loop's exit.
fn close_induction(
    cg: &mut ProgramCodegen<'_, '_>,
    phi: axle_codegen_kernel::PhiSeal<'_>,
    local_id: axle_hir::LocalId,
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
    body_bb: BasicBlock<'ctx>,
    continue_target: BasicBlock<'ctx>,
    exit_bb: BasicBlock<'ctx>,
}

fn emit_range_body<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sites: RangeBodySites<'ctx>,
    body: &HirBlock,
    arena_per_iteration: bool,
    arena_finalizers_per_iteration: bool,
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
    // Captured beside the bump position, and gated apart from it: the two
    // calls land in the hot loop, and a body of plain data — what the
    // per-iteration arena exists for — must keep paying nothing.
    let arena_finalizer_mark = if arena_finalizers_per_iteration {
        Some(crate::hir_codegen::alloc::arena_finalizer::emit_mark(cg)?)
    } else {
        None
    };
    // Both marks ride the loop context so `break` / `continue` run and rewind
    // on their own edges too (`stmt::break_continue`).
    let ffi_string_depth = cg.push_loop_context(
        sites.continue_target,
        sites.exit_bb,
        arena_mark,
        arena_finalizer_mark,
    );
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
        // Registered teardowns first: their objects live in the chunks the
        // rewind is about to hand back, and the next iteration bumps into
        // those same chunks.
        if let Some(at) = arena_finalizer_mark {
            crate::hir_codegen::alloc::arena_finalizer::emit_run_to(cg, at)?;
        }
        if let Some(mark) = arena_mark {
            crate::hir_codegen::alloc::arena_inline::emit_arena_reset_to_mark(cg, mark)?;
        }
    }
    cg.state.scopes.loop_stack.pop();
    Ok(())
}
