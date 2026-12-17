//! Reductions: the seed each vector accumulator starts from, the lane-wise
//! update, and the fold of the lanes into the scalar accumulator.
//!
//! Entry: the plan's accumulator count and the description's `Reduce`
//! statements. Exit: one [`Reduction`] per statement, holding `accumulators`
//! independent vector locals, and the statements that seed and finish them.
//!
//! Splitting a fold into per-lane partials reorders it. That is exact for every
//! integer operator here and for `min` / `max`, and the engine allows it for a
//! float only when the function has opted into reassociation. An idempotent
//! operator starts every lane from the accumulator's own value, so no identity
//! literal is needed and the horizontal step already includes it; the others
//! start at their identity and fold the scalar accumulator in once at the end.

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{ArithOp, BitOp};
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorOp, VectorShape};

use axle_hir::expr::HirExpr;
use axle_hir::stmt::HirStmt;

use axle_sema_kernel::vectorize::{AccumulatorId, Lane, ReduceOp, Stmt};

use super::chunk::ReduceOperand;
use super::Emission;
use crate::hir_passes::loops::auto_vectorize::refusal::Refusal;
use crate::hir_passes::loops::auto_vectorize::site::AccumulatorSite;
use crate::hir_passes::loops::auto_vectorize::Vectorizer;

/// One reduction of the body, split across `vector_accumulators.len()` independent chains.
pub(super) struct Reduction {
    pub(super) accumulator: AccumulatorId,
    pub(super) op: ReduceOp,
    pub(super) lane: Lane,
    pub(super) vector_accumulators: Vec<LocalId>,
}

impl Vectorizer<'_> {
    /// Declare and seed every vector accumulator, appending the statements.
    pub(super) fn seed_reductions(
        &mut self,
        emission: &Emission<'_>,
        stmts: &mut Vec<HirStmt>,
    ) -> Result<Vec<Reduction>, Refusal> {
        let span = emission.site.span;
        let mut reductions = Vec::new();

        for stmt in &emission.description.stmts {
            let Stmt::Reduce {
                accumulator,
                op,
                operand,
            } = stmt
            else {
                continue;
            };

            let lane = emission.node(*operand)?.lane;
            let shape = emission.shape(lane)?;
            let vec_ty = shape.vec();
            let mut vector_accumulators = Vec::new();
            for _ in 0..emission.plan.accumulators {
                let seed = self.seed(emission, *accumulator, *op, shape)?;
                let local = self
                    .fresh_local(&vec_ty, span)
                    .ok_or_else(Refusal::exhausted)?;
                stmts.push(self.declare(local, &vec_ty, seed, span));
                vector_accumulators.push(local);
            }
            reductions.push(Reduction {
                accumulator: *accumulator,
                op: *op,
                lane,
                vector_accumulators,
            });
        }

        Ok(reductions)
    }

    /// `vacc_chain = vacc_chain ⊕ operand` for every reduction, over one chain.
    pub(super) fn accumulate(
        &mut self,
        emission: &Emission<'_>,
        reductions: &[Reduction],
        operands: Vec<ReduceOperand>,
        chain: usize,
    ) -> Result<Vec<HirStmt>, Refusal> {
        let span = emission.site.span;
        let mut stmts = Vec::new();

        if reductions.len() != operands.len() {
            return Err(Refusal::inconsistent());
        }

        for (reduction, operand) in reductions.iter().zip(operands) {
            // The two lists come from one walk of the body, in its order; an
            // operand paired with another accumulator's chain would fold one
            // reduction into the other, so the pairing is checked, not assumed.
            if operand.accumulator != reduction.accumulator || operand.op != reduction.op {
                return Err(Refusal::inconsistent());
            }

            let vector_accumulator = *reduction
                .vector_accumulators
                .get(chain)
                .ok_or_else(Refusal::inconsistent)?;
            let shape = emission.shape(operand.lane)?;
            let current = self.local_ref(vector_accumulator, &shape.vec(), span);
            let updated = self.lane_update(reduction.op, shape, current, operand.value, span);
            stmts.push(self.assign_statement(vector_accumulator, updated, span));
        }

        Ok(stmts)
    }

    /// Combine the chains of each reduction and fold the lanes into the scalar
    /// accumulator, appending the statements.
    pub(super) fn finish_reductions(
        &mut self,
        emission: &Emission<'_>,
        reductions: &[Reduction],
        stmts: &mut Vec<HirStmt>,
    ) -> Result<(), Refusal> {
        let span = emission.site.span;

        for reduction in reductions {
            let shape = emission.shape(reduction.lane)?;
            let vec_ty = shape.vec();
            let (first, rest) = reduction
                .vector_accumulators
                .split_first()
                .ok_or_else(Refusal::inconsistent)?;
            for other in rest {
                let current = self.local_ref(*first, &vec_ty, span);
                let beside = self.local_ref(*other, &vec_ty, span);
                let merged = self.lane_update(reduction.op, shape, current, beside, span);
                stmts.push(self.assign_statement(*first, merged, span));
            }

            let site = emission.accumulator(reduction.accumulator)?;
            let lanes = self.local_ref(*first, &vec_ty, span);
            let folded = self.horizontal(reduction.op, shape, site, lanes, span)?;
            stmts.push(self.assign_statement(site.local, folded, span));
        }

        Ok(())
    }

    /// What a vector accumulator holds before the first iteration.
    fn seed(
        &mut self,
        emission: &Emission<'_>,
        accumulator: AccumulatorId,
        op: ReduceOp,
        shape: VectorShape,
    ) -> Result<HirExpr, Refusal> {
        let span = emission.site.span;
        let site = emission.accumulator(accumulator)?;

        if op.is_idempotent() {
            let current = self.local_ref(site.local, &site.ty, span);
            return Ok(self.splat(&current, shape));
        }

        let elem_ty = shape.elem.to_hir_type();
        let identity = match (op, shape.elem.is_float()) {
            (ReduceOp::Mul, true) => self.float_lit(1.0, &elem_ty, span),
            (ReduceOp::Mul, false) => self.int_lit(1, &elem_ty, span),
            (_, true) => self.float_lit(0.0, &elem_ty, span),
            (_, false) => self.int_lit(0, &elem_ty, span),
        };

        Ok(self.splat(&identity, shape))
    }

    /// `current ⊕ operand` lane by lane.
    fn lane_update(
        &mut self,
        op: ReduceOp,
        shape: VectorShape,
        current: HirExpr,
        operand: HirExpr,
        span: Span,
    ) -> HirExpr {
        let vec_ty = shape.vec();

        match op {
            ReduceOp::Add => self.arith(ArithOp::Add, current, operand, &vec_ty, span),
            ReduceOp::Mul => self.arith(ArithOp::Mul, current, operand, &vec_ty, span),
            ReduceOp::And => self.bit(BitOp::And, current, operand, &vec_ty, span),
            ReduceOp::Or => self.bit(BitOp::Or, current, operand, &vec_ty, span),
            ReduceOp::Xor => self.bit(BitOp::Xor, current, operand, &vec_ty, span),
            ReduceOp::Max => self.extremum(
                VectorOp::LaneMax,
                VectorOp::Gt,
                shape,
                current,
                operand,
                span,
            ),
            ReduceOp::Min => self.extremum(
                VectorOp::LaneMin,
                VectorOp::Lt,
                shape,
                current,
                operand,
                span,
            ),
        }
    }

    /// The larger or smaller of each lane pair: the lane-wise builtin for
    /// integers, a comparison and a select for floats, which have no such
    /// builtin.
    fn extremum(
        &mut self,
        integer_op: VectorOp,
        float_relation: VectorOp,
        shape: VectorShape,
        current: HirExpr,
        operand: HirExpr,
        span: Span,
    ) -> HirExpr {
        if !shape.elem.is_float() {
            return self.vector_call(shape, integer_op, vec![current, operand], span);
        }

        let mask = self.vector_call(
            shape,
            float_relation,
            vec![operand.clone(), current.clone()],
            span,
        );
        self.vector_call(shape, VectorOp::Select, vec![mask, operand, current], span)
    }

    /// The scalar the lanes of `lanes` fold into.
    fn horizontal(
        &mut self,
        op: ReduceOp,
        shape: VectorShape,
        site: &AccumulatorSite,
        lanes: HirExpr,
        span: Span,
    ) -> Result<HirExpr, Refusal> {
        let elem_ty = shape.elem.to_hir_type();

        match op {
            ReduceOp::Add => {
                let sum = self.vector_call(shape, VectorOp::Sum, vec![lanes], span);
                let current = self.local_ref(site.local, &site.ty, span);
                Ok(self.arith(ArithOp::Add, current, sum, &elem_ty, span))
            }
            ReduceOp::Max => Ok(self.vector_call(shape, VectorOp::Max, vec![lanes], span)),
            ReduceOp::Min => Ok(self.vector_call(shape, VectorOp::Min, vec![lanes], span)),
            ReduceOp::And | ReduceOp::Or => self.lane_chain(op, shape, &lanes, None, span),
            ReduceOp::Xor | ReduceOp::Mul => {
                let current = self.local_ref(site.local, &site.ty, span);
                self.lane_chain(op, shape, &lanes, Some(current), span)
            }
        }
    }

    /// `start ⊕ lane0 ⊕ lane1 ⊕ …` through one extraction per lane, for the
    /// operators with no horizontal builtin.
    fn lane_chain(
        &mut self,
        op: ReduceOp,
        shape: VectorShape,
        lanes: &HirExpr,
        start: Option<HirExpr>,
        span: Span,
    ) -> Result<HirExpr, Refusal> {
        let elem_ty = shape.elem.to_hir_type();
        let mut chain = start;

        for lane in 0..shape.lanes {
            let at = self.int_lit(i128::from(lane), &HirType::I32, span);
            let value = self.vector_call(shape, VectorOp::Extract, vec![lanes.clone(), at], span);
            chain = Some(match chain {
                None => value,
                Some(so_far) => self.fold_scalar(op, so_far, value, &elem_ty, span)?,
            });
        }
        chain.ok_or_else(Refusal::inconsistent)
    }

    fn fold_scalar(
        &mut self,
        op: ReduceOp,
        lhs: HirExpr,
        rhs: HirExpr,
        ty: &HirType,
        span: Span,
    ) -> Result<HirExpr, Refusal> {
        match op {
            ReduceOp::Mul => Ok(self.arith(ArithOp::Mul, lhs, rhs, ty, span)),
            ReduceOp::And => Ok(self.bit(BitOp::And, lhs, rhs, ty, span)),
            ReduceOp::Or => Ok(self.bit(BitOp::Or, lhs, rhs, ty, span)),
            ReduceOp::Xor => Ok(self.bit(BitOp::Xor, lhs, rhs, ty, span)),
            ReduceOp::Add | ReduceOp::Min | ReduceOp::Max => Err(Refusal::inconsistent()),
        }
    }
}
