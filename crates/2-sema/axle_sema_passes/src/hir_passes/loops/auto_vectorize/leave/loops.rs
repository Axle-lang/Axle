//! The vector loops the rewrite is made of: the interleaved main loop and the
//! single-vector cleanup.
//!
//! Entry: an [`Emission`]. Exit: `for` statements, each the canonical
//! `for (let iv = start; iv < limit; iv = iv + step)` over a counter of its
//! own, and the restated guards. The canonical shape is what the trip-count,
//! bounds and index-exactness analyses read a counted loop from; a counter
//! shared across loops would hide it from them.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{ArithOp, CmpOp};

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{
    HirBlock, HirBoundsPrecheck, HirForLoopStmt, HirLoopMeta, HirStmt, HirStmtKind, LoopRole,
};

use super::chunk::Chunk;
use super::reduction::Reduction;
use super::Emission;
use crate::hir_passes::loops::auto_vectorize::refusal::Refusal;
use crate::hir_passes::loops::auto_vectorize::Vectorizer;

/// Where a counted loop starts, how far each trip moves, and where it stops.
struct Steps {
    start: HirExpr,
    step: i128,
    limit: HirExpr,
}

impl Vectorizer<'_> {
    /// The guards the vector loop restates once, before its first test: each
    /// against the end of the whole range, a bound of the source loop that a
    /// later bounds analysis reads against the buffer's length.
    pub(super) fn restated_guards(
        &mut self,
        emission: &Emission<'_>,
    ) -> Result<Vec<HirBoundsPrecheck>, Refusal> {
        let span = emission.site.span;
        let ty = emission.site.counter_ty.clone();
        let mut prechecks = Vec::with_capacity(emission.plan.guards.accesses.len());

        for owed in &emission.plan.guards.accesses {
            let end = self.range_end(emission);
            let buffer = emission.buffer(owed.buffer)?;
            let precheck = buffer.precheck(*owed, emission.plan.guards.start, end, &mut |v| {
                self.int_lit(v, &ty, span)
            });
            prechecks.push(precheck);
        }

        Ok(prechecks)
    }

    /// The loop that runs the interleaved chunks, carrying the restated guards.
    pub(super) fn main_loop(
        &mut self,
        emission: &Emission<'_>,
        reductions: &[Reduction],
        guards: Vec<HirBoundsPrecheck>,
    ) -> Result<HirStmt, Refusal> {
        let span = emission.site.span;
        let ty = emission.site.counter_ty.clone();
        let counter = self.fresh_local(&ty, span).ok_or_else(Refusal::exhausted)?;
        let mut body = Vec::new();

        for chain in 0..emission.plan.accumulators {
            let chunk = Chunk {
                counter,
                base: i128::from(chain) * emission.lane_width(),
            };

            let built = self.chunk_body(emission, chunk)?;
            body.extend(built.stmts);
            let index = usize::try_from(chain).map_err(|_| Refusal::inconsistent())?;
            body.extend(self.accumulate(emission, reductions, built.operands, index)?);
        }

        let limit = self.build_n_vec(emission.site.lane_span(), &ty, emission.chunk_width(), span);
        let start = emission.site.lo.clone();
        let steps = Steps {
            start,
            step: emission.chunk_width(),
            limit,
        };

        Ok(self.counted_loop(emission, counter, steps, body, guards))
    }

    /// The single-vector loop that covers the whole vectors the interleaved one
    /// left, feeding the first chain. It starts where the interleaved loop
    /// stopped, recomputed from the range rather than read off that loop's
    /// counter.
    pub(super) fn cleanup_loop(
        &mut self,
        emission: &Emission<'_>,
        reductions: &[Reduction],
    ) -> Result<HirStmt, Refusal> {
        let span = emission.site.span;
        let ty = emission.site.counter_ty.clone();
        let counter = self.fresh_local(&ty, span).ok_or_else(Refusal::exhausted)?;
        let chunk = Chunk { counter, base: 0 };
        let built = self.chunk_body(emission, chunk)?;
        let mut body = built.stmts;
        body.extend(self.accumulate(emission, reductions, built.operands, 0)?);
        let limit = self.build_n_vec(emission.site.lane_span(), &ty, emission.lane_width(), span);
        let start = self.build_n_vec(emission.site.lane_span(), &ty, emission.chunk_width(), span);
        let steps = Steps {
            start,
            step: emission.lane_width(),
            limit,
        };

        Ok(self.counted_loop(emission, counter, steps, body, Vec::new()))
    }

    /// `for (let counter = start; counter < limit; counter = counter + step)`.
    fn counted_loop(
        &mut self,
        emission: &Emission<'_>,
        counter: LocalId,
        steps: Steps,
        body: Vec<HirStmt>,
        guards: Vec<HirBoundsPrecheck>,
    ) -> HirStmt {
        let span = emission.site.span;
        let ty = &emission.site.counter_ty;
        let init = self.declare(counter, ty, steps.start, span);
        let counter_ref = self.local_ref(counter, ty, span);
        let condition = self.compare(CmpOp::Less, counter_ref, steps.limit, ty, span);
        let counter_ref = self.local_ref(counter, ty, span);
        let stride = self.int_lit(steps.step, ty, span);
        let next = self.arith(ArithOp::Add, counter_ref, stride, ty, span);
        let update = self.assign_local(counter, next, span);
        let mut meta = HirLoopMeta::default();
        meta.set_role(LoopRole::VectorMain);
        HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: Some(Box::new(init)),
                condition: Some(condition),
                update: Some(update),
                body: HirBlock::new(body, span),
                meta,
                bounds_prechecks: guards,
            }),
            span,
        )
    }
}
