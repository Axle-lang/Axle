//! The vector value of one node of the description, over one chunk.
//!
//! Entry: a [`ChunkLowering`] and the id of a node the engine accepted. Exit:
//! the HIR expression computing that node for every lane of the chunk, or the
//! inconsistency refusal when the node is one the engine never lets reach a
//! lane (the induction, an accumulator). A mask node is built as the integer
//! mask of its lane.
//!
//! Every operation is rebuilt as the body wrote it; the one rewrite is the
//! fused multiply-add, and only where the plan lists the addition.

use axle_diagnostics::Span;
use axle_hir_core::ops::{ArithOp, BitOp};
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorOp, VectorShape};

use axle_hir::expr::HirExpr;

use axle_sema_kernel::vectorize::{
    Access, AccessShape, BinaryOp, Expr, ExprId, FusedMultiplyAdd, UnaryOp as LaneUnary,
};

use super::chunk::ChunkLowering;
use crate::hir_passes::loops::auto_vectorize::refusal::Refusal;
use crate::hir_passes::loops::auto_vectorize::{lane, Vectorizer};

impl Vectorizer<'_> {
    /// The vector value of the node `id` over the chunk.
    pub(super) fn vector_of(
        &mut self,
        lowering: &ChunkLowering<'_, '_>,
        id: ExprId,
    ) -> Result<HirExpr, Refusal> {
        let emission = lowering.emission;
        let span = emission.site.span;
        let node = emission.node(id)?;
        let shape = emission.shape(node.lane)?;

        match &node.expr {
            Expr::Load(access) => self.load(lowering, shape, access),
            Expr::Invariant => {
                let scalar = emission
                    .site
                    .invariants
                    .get(&id)
                    .ok_or_else(Refusal::inconsistent)?;
                Ok(self.splat(scalar, shape))
            }
            Expr::Temp(temp) => {
                let local = lowering.local_of(*temp)?;
                let ty = emission.vector_type(id)?;
                Ok(self.local_ref(local, &ty, span))
            }
            Expr::Compare { .. } | Expr::MaskBinary { .. } | Expr::MaskNot { .. } => {
                self.mask_value(lowering, id)
            }
            Expr::Unary { op, operand } => {
                let operand = self.vector_of(lowering, *operand)?;
                Ok(self.unary(*op, operand, shape, span))
            }
            Expr::Binary { op, lhs, rhs, .. } => match emission.plan.fusion_of(id) {
                Some(fusion) => self.fused(lowering, shape, fusion),
                None => {
                    let lhs = self.vector_of(lowering, *lhs)?;
                    let rhs = self.vector_of(lowering, *rhs)?;
                    Ok(self.binary(*op, lhs, rhs, &shape.vec(), span))
                }
            },
            Expr::Select {
                condition,
                taken,
                otherwise,
            } => {
                let taken = self.vector_of(lowering, *taken)?;
                let otherwise = self.vector_of(lowering, *otherwise)?;
                self.select(lowering, shape, *condition, taken, otherwise)
            }
            Expr::Convert { operand } => {
                let from = emission.shape(emission.node(*operand)?.lane)?;
                let to = lane::elem_of(node.lane).ok_or_else(Refusal::inconsistent)?;
                let operand = self.vector_of(lowering, *operand)?;
                Ok(self.vector_call(from, VectorOp::Convert { to }, vec![operand], span))
            }
            Expr::Induction | Expr::Accumulator(_) | Expr::Opaque(_) => {
                Err(Refusal::inconsistent())
            }
        }
    }

    /// The lanes `access` reads: consecutive elements, or one member of
    /// consecutive records.
    fn load(
        &mut self,
        lowering: &ChunkLowering<'_, '_>,
        shape: VectorShape,
        access: &Access,
    ) -> Result<HirExpr, Refusal> {
        let emission = lowering.emission;
        let span = emission.site.span;
        let receiver = emission.buffer(access.buffer)?.receiver.clone();

        match access.shape().map_err(Refusal::of)? {
            AccessShape::Unit { offset } => {
                let wrap = emission.plan.index_wrap(access.buffer, offset);
                let index = self.chunk_index(emission, lowering.chunk, offset, wrap)?;
                Ok(self.vector_call(shape, VectorOp::Load, vec![receiver, index], span))
            }
            AccessShape::Member { stride, member } => {
                let index = self.record_index(emission, lowering.chunk, stride)?;
                let op = VectorOp::LoadInterleaved {
                    stride: u8::try_from(stride).map_err(|_| Refusal::inconsistent())?,
                    member: u8::try_from(member).map_err(|_| Refusal::inconsistent())?,
                };

                Ok(self.vector_call(shape, op, vec![receiver, index], span))
            }
        }
    }

    /// `op` applied to every lane of `operand`.
    fn unary(
        &mut self,
        op: LaneUnary,
        operand: HirExpr,
        shape: VectorShape,
        span: Span,
    ) -> HirExpr {
        let vec_ty = shape.vec();

        match op {
            LaneUnary::Negate => self.negate(operand, &vec_ty, span),
            LaneUnary::Complement => self.bit_not(operand, &vec_ty, span),
        }
    }

    /// `lhs op rhs`, lane by lane.
    fn binary(
        &mut self,
        op: BinaryOp,
        lhs: HirExpr,
        rhs: HirExpr,
        vec_ty: &HirType,
        span: Span,
    ) -> HirExpr {
        match op {
            BinaryOp::Add => self.arith(ArithOp::Add, lhs, rhs, vec_ty, span),
            BinaryOp::Sub => self.arith(ArithOp::Sub, lhs, rhs, vec_ty, span),
            BinaryOp::Mul => self.arith(ArithOp::Mul, lhs, rhs, vec_ty, span),
            BinaryOp::Div => self.arith(ArithOp::Div, lhs, rhs, vec_ty, span),
            BinaryOp::Rem => self.arith(ArithOp::Mod, lhs, rhs, vec_ty, span),
            BinaryOp::And => self.bit(BitOp::And, lhs, rhs, vec_ty, span),
            BinaryOp::Or => self.bit(BitOp::Or, lhs, rhs, vec_ty, span),
            BinaryOp::Xor => self.bit(BitOp::Xor, lhs, rhs, vec_ty, span),
            BinaryOp::ShiftLeft => self.bit(BitOp::Shl, lhs, rhs, vec_ty, span),
            BinaryOp::ShiftRight => self.bit(BitOp::Shr, lhs, rhs, vec_ty, span),
            BinaryOp::ShiftRightLogical => self.bit(BitOp::Ushr, lhs, rhs, vec_ty, span),
        }
    }

    /// The addition `fusion` names, as one `fma` over its product's two
    /// factors and its other operand.
    fn fused(
        &mut self,
        lowering: &ChunkLowering<'_, '_>,
        shape: VectorShape,
        fusion: &FusedMultiplyAdd,
    ) -> Result<HirExpr, Refusal> {
        let emission = lowering.emission;
        let Expr::Binary {
            lhs: factor,
            rhs: multiplier,
            ..
        } = &emission.node(fusion.product)?.expr
        else {
            return Err(Refusal::inconsistent());
        };

        let factor = self.vector_of(lowering, *factor)?;
        let multiplier = self.vector_of(lowering, *multiplier)?;
        let addend = self.vector_of(lowering, fusion.addend)?;
        Ok(self.vector_call(
            shape,
            VectorOp::Fma,
            vec![factor, multiplier, addend],
            emission.site.span,
        ))
    }
}
