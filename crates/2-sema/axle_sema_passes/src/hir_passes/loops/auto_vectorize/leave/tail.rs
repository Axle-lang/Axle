//! The remainder: how the iterations the vector loops did not reach are run.
//!
//! Entry: an [`Emission`] and the statements built so far. Exit: the plan's
//! [`Tail`] appended — nothing, a scalar loop over what is left, or one more
//! vector ending at the last iteration — and the source counter left at the
//! value the scalar loop would have ended on.

use axle_hir_core::ops::{ArithOp, CmpOp};
use axle_hir_core::ty::HirType;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExprKind, HirRangeBinary};
use axle_hir::stmt::{
    HirBlock, HirElse, HirForOfStmt, HirForPattern, HirIfStmt, HirStmt, HirStmtKind,
};

use axle_sema_kernel::vectorize::{OverlapEntry, Tail};

use super::chunk::Chunk;
use super::Emission;
use crate::hir_passes::loops::auto_vectorize::refusal::Refusal;
use crate::hir_passes::loops::auto_vectorize::Vectorizer;

impl Vectorizer<'_> {
    /// Cover the iterations the vectors did not reach, as the plan says.
    pub(super) fn append_tail(
        &mut self,
        emission: &Emission<'_>,
        stmts: &mut Vec<HirStmt>,
    ) -> Result<(), Refusal> {
        match emission.plan.tail {
            Tail::Empty => Ok(()),
            Tail::Scalar => {
                let tail = self.scalar_tail(emission);
                stmts.push(tail);
                Ok(())
            }
            Tail::Overlap(entry) => self.overlap_tail(emission, entry, stmts),
        }
    }

    /// Leave the counter of a counted `while` where the scalar loop left it: at
    /// the end of the range, or at the first value it was seeded with when the
    /// range is empty. Nothing runs between the seed and the loop, so the
    /// counter already holds that first value.
    pub(super) fn settle_counter(&mut self, emission: &Emission<'_>, stmts: &mut Vec<HirStmt>) {
        let Some(counter) = emission.site.counter_after else {
            return;
        };

        let span = emission.site.span;
        let ty = emission.site.counter_ty.clone();
        let first = emission.site.lo.clone();
        let reached_end = self.range_end(emission);
        let reached = self.compare(CmpOp::Greater, reached_end, first, &ty, span);
        let end = self.range_end(emission);
        let store = self.assign_statement(counter, end, span);
        let settle = HirIfStmt {
            condition: reached,
            then_block: HirBlock::new(vec![store], span),
            else_arm: None,
        };
        stmts.push(HirStmt::new(HirStmtKind::If(settle), span));
    }

    /// `for i of n_vec..hi { <original body> }` — the original loop over the
    /// iterations the vector loop did not cover, reusing its body and induction.
    fn scalar_tail(&mut self, emission: &Emission<'_>) -> HirStmt {
        let span = emission.site.span;
        let ty = emission.site.counter_ty.clone();
        let n_vec = self.build_n_vec(emission.site.lane_span(), &ty, emission.lane_width(), span);
        let iterable = self.build_expr(
            span,
            HirType::Range(Box::new(ty)),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: emission.site.inclusion.is_inclusive(),
                lo: Box::new(n_vec),
                hi: Box::new(emission.site.hi.clone()),
                signedness: emission.site.range_signedness,
            }),
        );
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(emission.site.induction),
                iterable,
                body: emission.site.remainder_body(),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            span,
        )
    }

    /// One more vector, over the last `lanes` iterations of the range.
    ///
    /// It replays up to one vector's worth of iterations the main loop already
    /// ran, which the plan allowed because running one twice changes nothing.
    /// With a runtime count the vector runs only after a full one did — else
    /// the range is shorter than a vector and the scalar loop covers it.
    fn overlap_tail(
        &mut self,
        emission: &Emission<'_>,
        entry: OverlapEntry,
        stmts: &mut Vec<HirStmt>,
    ) -> Result<(), Refusal> {
        let span = emission.site.span;
        let ty = emission.site.counter_ty.clone();
        let end = self.range_end(emission);
        let width = self.int_lit(emission.lane_width(), &ty, span);
        let last_start = self.arith(ArithOp::Sub, end, width, &ty, span);
        let counter = self.fresh_local(&ty, span).ok_or_else(Refusal::exhausted)?;
        let mut vector = vec![self.declare(counter, &ty, last_start, span)];
        let body = self.chunk_body(emission, Chunk { counter, base: 0 })?;
        vector.extend(body.stmts);

        match entry {
            OverlapEntry::Always => stmts.extend(vector),
            OverlapEntry::WhenRoom => {
                let guarded = self.when_a_vector_ran(emission, vector);
                stmts.push(guarded);
            }
        }

        Ok(())
    }

    /// `if (n_vec > lo) { if (n_vec < end) { vector } } else { scalar tail }`.
    fn when_a_vector_ran(&mut self, emission: &Emission<'_>, vector: Vec<HirStmt>) -> HirStmt {
        let span = emission.site.span;
        let ty = emission.site.counter_ty.clone();
        let lane_span = emission.site.lane_span();
        let n_vec = self.build_n_vec(lane_span, &ty, emission.lane_width(), span);
        let first = emission.site.lo.clone();
        let ran = self.compare(CmpOp::Greater, n_vec, first, &ty, span);
        let n_vec = self.build_n_vec(lane_span, &ty, emission.lane_width(), span);
        let end = self.range_end(emission);
        let remains = self.compare(CmpOp::Less, n_vec, end, &ty, span);
        let replay = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: remains,
                then_block: HirBlock::new(vector, span),
                else_arm: None,
            }),
            span,
        );
        let scalar = self.scalar_tail(emission);
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: ran,
                then_block: HirBlock::new(vec![replay], span),
                else_arm: Some(HirElse::Block(HirBlock::new(vec![scalar], span))),
            }),
            span,
        )
    }
}
