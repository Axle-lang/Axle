//! Unified loop lowering for `while` / `do-while` / `for`.
//!
//! [`HirLoopBuilder`] captures the variation as [`LoopShape`] and
//! runs the shared plumbing in one place: allocate basic blocks,
//! seed the pre-header branch, position on the condition block,
//! push a `LoopContext` (via `push_loop_context`), lower the body,
//! conditionally branch
//! back, land on the exit block.

use axle_hir::{HirBlock, HirExpr, HirStmt, HirTripCount, LoopUnrollDirective};

use self::emit::{
    emit_body_and_latch, emit_condition, emit_update_block, IterationScope, LoopBlocks,
};
use super::{dispatch_stmt, ProgramCodegen};
use crate::error::{msg, CodegenError};
use crate::{error, labels};

/// Which kind of loop is being lowered. Determines where the
/// condition lives and where `continue` branches.
#[derive(Clone, Copy, Debug)]
pub(super) enum LoopShape {
    /// `while (cond) { body }` — condition in the header block;
    /// `continue` branches to the header.
    While,
    /// `do { body } while (cond)` — body first, condition after;
    /// `continue` branches to the condition block.
    DoWhile,
    /// `for (init; cond; update) { body }` — init before the
    /// header, condition in the header, optional update block;
    /// `continue` branches to the update block (or header if
    /// there is no update).
    For,
}

pub(super) struct HirLoopBuilder<'cg, 'ctx, 'hir, 'r> {
    cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
    shape: LoopShape,
    init: Option<&'r HirStmt>,
    condition: Option<&'r HirExpr>,
    update: Option<&'r HirExpr>,
    vectorize_hint: Option<axle_common::VectorizeHint>,
    arena_per_iteration: bool,
    /// `HirLoopMeta::arena_finalizers_per_iteration` — implied by the flag
    /// above, and gated apart from it because the pair of calls it emits lands
    /// in the hot loop.
    arena_finalizers_per_iteration: bool,
    bounds_prechecks: &'r [axle_hir::HirBoundsPrecheck],
    /// `HirLoopMeta::trip_count` — what sema proved about how many times
    /// this loop runs. The back-edge `!prof` weight is a function of it.
    trip_count: HirTripCount,
}

impl<'cg, 'ctx, 'hir, 'r> HirLoopBuilder<'cg, 'ctx, 'hir, 'r> {
    pub(super) fn new(cg: &'cg mut ProgramCodegen<'ctx, 'hir>, shape: LoopShape) -> Self {
        Self {
            cg,
            shape,
            init: None,
            condition: None,
            update: None,
            vectorize_hint: None,
            arena_per_iteration: false,
            arena_finalizers_per_iteration: false,
            bounds_prechecks: &[],
            trip_count: HirTripCount::Unknown,
        }
    }

    pub(super) fn with_bounds_prechecks(
        mut self,
        prechecks: &'r [axle_hir::HirBoundsPrecheck],
    ) -> Self {
        self.bounds_prechecks = prechecks;
        self
    }

    pub(super) fn with_init(mut self, init: &'r HirStmt) -> Self {
        self.init = Some(init);
        self
    }

    pub(super) fn with_condition(mut self, condition: &'r HirExpr) -> Self {
        self.condition = Some(condition);
        self
    }

    pub(super) fn with_update(mut self, update: &'r HirExpr) -> Self {
        self.update = Some(update);
        self
    }

    pub(super) fn with_vectorize_hint(mut self, hint: Option<axle_common::VectorizeHint>) -> Self {
        self.vectorize_hint = hint;
        self
    }

    /// Both halves of the loop's arena scope, taken together because the
    /// second is meaningless without the first: a body that is not
    /// per-iteration scoped rewinds with its function, which runs its own
    /// registered teardowns. Passing them as one pair is what stops a caller
    /// from setting the rewind and forgetting the teardowns it now owes.
    pub(super) fn with_arena_scope(mut self, per_iteration: bool, finalizers: bool) -> Self {
        self.arena_per_iteration = per_iteration;
        self.arena_finalizers_per_iteration = finalizers;
        self
    }

    pub(super) fn with_trip_count(mut self, trip_count: HirTripCount) -> Self {
        self.trip_count = trip_count;
        self
    }

    /// Emit the full loop — BBs, terminators, body, and the break /
    /// continue context — then leave the builder positioned on the
    /// exit block so subsequent statements drop in naturally.
    pub(super) fn build(self, body: &HirBlock) -> Result<(), CodegenError> {
        let Self {
            cg,
            shape,
            init,
            condition,
            update,
            vectorize_hint,
            arena_per_iteration,
            arena_finalizers_per_iteration,
            bounds_prechecks,
            trip_count,
        } = self;

        if let Some(i) = init {
            dispatch_stmt::lower(cg, i)?;
        }
        // Hoisted bounds prechecks, emitted in the preheader before the branch
        // into the header: a failing bound traps once, and the body's `arr[i]`
        // guards were flipped to `Elided` by `hir_analyses::loop_bounds_hoist`.
        precheck::emit_bounds_prechecks(cg, bounds_prechecks)?;

        let blocks = LoopBlocks::open(cg, shape, update.is_some())?;
        // A `do-while` runs its body before testing, so the preheader jumps
        // straight into it; every other shape tests first.
        cg.ir().br(match shape {
            LoopShape::While | LoopShape::For => blocks.header,
            LoopShape::DoWhile => blocks.body,
        })?;

        emit_condition(cg, shape, condition, &blocks, trip_count)?;

        let body_latch = emit_body_and_latch(
            cg,
            shape,
            &blocks,
            body,
            IterationScope {
                arena_per_iteration,
                arena_finalizers_per_iteration,
            },
        )?;
        let latch_br = emit_update_block(cg, &blocks, update)?.or(body_latch);

        if let (Some(br), Some(hint)) = (latch_br, vectorize_hint) {
            metadata::attach_loop_metadata(cg, br, hint)?;
        }

        cg.ir().position(blocks.exit);
        Ok(())
    }
}

fn labels_for(shape: LoopShape) -> (&'static str, &'static str, &'static str) {
    match shape {
        LoopShape::While => (
            labels::LL_WHILE_HEADER,
            labels::LL_WHILE_BODY,
            labels::LL_WHILE_EXIT,
        ),
        LoopShape::DoWhile => (labels::LL_DO_COND, labels::LL_DO_BODY, labels::LL_DO_EXIT),
        LoopShape::For => (
            labels::LL_FOR_HEADER,
            labels::LL_FOR_BODY,
            labels::LL_FOR_EXIT,
        ),
    }
}

// ── Public entry points ────────────────────────────────────────────

pub(super) fn lower_while<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    w: &axle_hir::HirWhileStmt,
) -> Result<(), CodegenError> {
    let hint = vectorize_hint_from_directive(w.meta.unroll_directive);
    HirLoopBuilder::new(cg, LoopShape::While)
        .with_condition(&w.condition)
        .with_vectorize_hint(hint)
        .with_arena_scope(
            w.meta.arena_per_iteration,
            w.meta.arena_finalizers_per_iteration,
        )
        .with_bounds_prechecks(&w.bounds_prechecks)
        .with_trip_count(w.meta.trip_count)
        .build(&w.body)
}

pub(super) fn lower_do_while<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dw: &axle_hir::HirDoWhileStmt,
) -> Result<(), CodegenError> {
    let hint = vectorize_hint_from_directive(dw.meta.unroll_directive);
    HirLoopBuilder::new(cg, LoopShape::DoWhile)
        .with_condition(&dw.condition)
        .with_vectorize_hint(hint)
        .with_arena_scope(
            dw.meta.arena_per_iteration,
            dw.meta.arena_finalizers_per_iteration,
        )
        .with_trip_count(dw.meta.trip_count)
        .build(&dw.body)
}

/// Convert the sema-stamped `LoopUnrollDirective` into the
/// `Option<VectorizeHint>` shape `HirLoopBuilder::with_vectorize_hint`
/// expects. `NoVectorize` maps to `Disable` so a shape proven counter-productive
/// is not auto-vectorised.
pub(in crate::hir_codegen) fn vectorize_hint_from_directive(
    directive: axle_hir::LoopUnrollDirective,
) -> Option<axle_common::VectorizeHint> {
    use axle_common::VectorizeHint;

    match directive {
        LoopUnrollDirective::Inherit => None,
        LoopUnrollDirective::Source(h) => Some(h),
        LoopUnrollDirective::Disable => Some(VectorizeHint::UnrollDisable),
        LoopUnrollDirective::Boost(n) => Some(VectorizeHint::Unroll(n.get())),
        LoopUnrollDirective::NoVectorize => Some(VectorizeHint::Disable),
    }
}

pub(super) fn lower_for_loop<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fl: &axle_hir::HirForLoopStmt,
) -> Result<(), CodegenError> {
    let hint = vectorize_hint_from_directive(fl.meta.unroll_directive);
    let mut b = HirLoopBuilder::new(cg, LoopShape::For)
        .with_vectorize_hint(hint)
        .with_arena_scope(
            fl.meta.arena_per_iteration,
            fl.meta.arena_finalizers_per_iteration,
        )
        .with_bounds_prechecks(&fl.bounds_prechecks)
        .with_trip_count(fl.meta.trip_count);
    if let Some(i) = fl.init.as_deref() {
        b = b.with_init(i);
    }
    if let Some(c) = fl.condition.as_ref() {
        b = b.with_condition(c);
    }
    if let Some(u) = fl.update.as_ref() {
        b = b.with_update(u);
    }
    b.build(&fl.body)
}

/// Lower a `for x of <iterable>` statement.
///
/// `Range` is the only iterable shape Axle lowers today (the iterator
/// protocol has not landed). Every other `HirType` is matched
/// **explicitly** rather than via a `_` arm so that adding a future
/// iterable type (`Array`, an `Iterator` user type, …) breaks this
/// build until its lowering arm is written, instead of being silently
/// classified as "unsupported" at runtime (CONV-003's exhaustiveness
/// principle applied to the iterable type). The non-range arms emit a
/// `CodegenError::Unsupported`: `for x of <non-range>` is a genuine
/// user-facing limitation, surfaced loudly rather than hidden until
/// lld.
pub(super) fn lower_for_of<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fo: &axle_hir::HirForOfStmt,
) -> Result<(), CodegenError> {
    use axle_hir::HirType;

    match &fo.iterable.ty {
        HirType::Range(elem_ty) => {
            // Sema has already combined the source-level `@vectorize`
            // hint with the heuristic detectors (small-trip + nested →
            // disable, non-affine indexed read → boost) into one
            // decision attached to the loop payload. Codegen just reads
            // it — as it does every other field of the plan.
            let effective_hint = vectorize_hint_from_directive(fo.meta.unroll_directive);
            range::for_of_range(
                cg,
                &range::RangeLoopPlan {
                    pattern: &fo.pattern,
                    iterable: &fo.iterable,
                    elem_ty,
                    body: &fo.body,
                    vectorize_hint: effective_hint,
                    body_has_outer_continue: fo.has_outer_continue,
                    arena_per_iteration: fo.meta.arena_per_iteration,
                    arena_finalizers_per_iteration: fo.meta.arena_finalizers_per_iteration,
                    bounds_prechecks: &fo.bounds_prechecks,
                    trip_count: fo.meta.trip_count,
                },
            )
        }
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::ArenaRef(_, _)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TypeParam(_)
        | HirType::Error => Err(error::unsupported(msg::UNSUPPORTED_FOR_OVER_NON_RANGE)),
    }
}

mod bulk_bounds;
mod emit;
mod idiom;
mod metadata;
mod precheck;
mod range;
pub(super) use idiom::{lower_array_copy, lower_array_fill, lower_array_move};
