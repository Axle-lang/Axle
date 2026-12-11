//! The shared loop plumbing: [`HirLoopBuilder`] collects what a `while` /
//! `do-while` / `for` payload carries and emits the loop once.
//!
//! Entry: a [`LoopShape`] and the stamped facts of the statement (condition,
//! update, vectorise hint, arena scope, trip count, bounds prechecks). Exit:
//! the blocks, terminators, body and break / continue context are emitted and
//! the builder is positioned on the exit block.

use axle_common::VectorizeHint;
use axle_hir_core::verdict::HirTripCount;

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirBlock, HirBoundsPrecheck, HirLoopMeta, HirStmt};

use super::emit::{
    emit_body_and_latch, emit_condition, emit_update_block, open_blocks, HeaderTest,
    IterationScope, LoopIteration, UpdateStep,
};
use super::metadata;
use super::precheck;
use super::shape::LoopShape;
use crate::error::CodegenError;
use crate::{dispatch_stmt, ProgramCodegen};

/// Collects what a `while` / `do-while` / `for` payload carries and emits the
/// loop in [`Self::build`].
pub(super) struct HirLoopBuilder<'cg, 'ctx, 'hir, 'r> {
    cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
    shape: LoopShape,
    init: Option<&'r HirStmt>,
    condition: Option<&'r HirExpr>,
    update: Option<&'r HirExpr>,
    vectorize_hint: Option<VectorizeHint>,
    scope: IterationScope,
    bounds_prechecks: &'r [HirBoundsPrecheck],
    /// `HirLoopMeta::trip_count`: what sema proved about how often the loop
    /// runs, which decides the back-edge `!prof` weight.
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
            scope: IterationScope::default(),
            bounds_prechecks: &[],
            trip_count: HirTripCount::Unknown,
        }
    }

    pub(super) fn with_bounds_prechecks(mut self, prechecks: &'r [HirBoundsPrecheck]) -> Self {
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

    pub(super) fn with_vectorize_hint(mut self, hint: Option<VectorizeHint>) -> Self {
        self.vectorize_hint = hint;
        self
    }

    /// The loop's arena scope, taken from the stamped meta (see
    /// [`IterationScope`]).
    pub(super) fn with_arena_scope(mut self, meta: &HirLoopMeta) -> Self {
        self.scope = IterationScope::of(meta);
        self
    }

    pub(super) fn with_trip_count(mut self, trip_count: HirTripCount) -> Self {
        self.trip_count = trip_count;
        self
    }

    /// Emits the full loop (blocks, terminators, body, break / continue context)
    /// and leaves the builder on the exit block.
    pub(super) fn build(self, body: &HirBlock) -> Result<(), CodegenError> {
        let Self {
            cg,
            shape,
            init,
            condition,
            update,
            vectorize_hint,
            scope,
            bounds_prechecks,
            trip_count,
        } = self;

        if let Some(i) = init {
            dispatch_stmt::lower(cg, i)?;
        }
        // A failing bound traps once, in the preheader; `hir_analyses::loop_bounds_hoist`
        // flipped the body's `arr[i]` guards to `Elided`.
        precheck::emit_bounds_prechecks(cg, bounds_prechecks)?;

        let update_step = match update.is_some() {
            true => UpdateStep::Present,
            false => UpdateStep::Absent,
        };
        let blocks = open_blocks(cg, shape, update_step)?;
        // A `do-while` runs its body before testing, so the preheader jumps
        // straight into it; every other shape tests first.
        cg.ir().br(match shape {
            LoopShape::While | LoopShape::For => blocks.header,
            LoopShape::DoWhile => blocks.body,
        })?;

        let test = HeaderTest {
            shape,
            condition,
            blocks: &blocks,
            trip_count,
        };
        emit_condition(cg, test)?;

        let iteration = LoopIteration {
            shape,
            blocks: &blocks,
            body,
            scope,
        };
        let body_latch = emit_body_and_latch(cg, iteration)?;
        let latch_br = emit_update_block(cg, &blocks, update)?.or(body_latch);

        if let (Some(br), Some(hint)) = (latch_br, vectorize_hint) {
            metadata::attach_loop_metadata(cg, br, hint)?;
        }

        cg.ir().position(blocks.exit);
        Ok(())
    }
}
