//! A select over a mask, and the mask a node stands for.
//!
//! Entry: the condition node and the two vector arms already built. Exit: one
//! `Select` call whose mask the condition produced, and for a mask node the
//! integer vector it computes (`-1` where it holds, `0` elsewhere), which is
//! what a named mask is bound to and what `&`, `|` and `~` join. The vector
//! builtins have `eq`, `lt` and `gt`; the other three relations are their exact
//! compositions:
//!
//! | relation | mask | note |
//! |---|---|---|
//! | `<` `>` `==` | the builtin | |
//! | `<=` `>=` on floats | `lt \| eq`, `gt \| eq` | a NaN lane is false in both halves, as in the scalar compare |
//! | `<=` `>=` on integers | `gt`, `lt`, arms swapped | the negation of one builtin, no second comparison |
//! | `!=` | `eq`, arms swapped | a NaN lane is not equal, so it takes the `!=` arm |

use axle_hir_core::ops::BitOp;
use axle_hir_core::vector::{VectorOp, VectorShape};

use axle_hir::expr::HirExpr;

use axle_sema_kernel::vectorize::{CompareOp, Expr, ExprId, MaskOp, Node};

use super::chunk::ChunkLowering;
use crate::hir_passes::loops::auto_vectorize::refusal::Refusal;
use crate::hir_passes::loops::auto_vectorize::Vectorizer;

/// Whether the mask is true where the written relation holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Polarity {
    /// The mask is the relation.
    Direct,
    /// The mask is its negation: the arms swap.
    Inverted,
}

impl Vectorizer<'_> {
    /// `select(mask(condition), taken, otherwise)` in the arms' shape.
    ///
    /// A bare comparison reaches the select by its polarity, which swaps the
    /// arms where the relation is the negation of a builtin; any other mask is
    /// the vector it computes.
    pub(super) fn select(
        &mut self,
        lowering: &ChunkLowering<'_, '_>,
        shape: VectorShape,
        condition: ExprId,
        taken: HirExpr,
        otherwise: HirExpr,
    ) -> Result<HirExpr, Refusal> {
        let emission = lowering.emission;
        let span = emission.site.span;
        if !emission.plan.is_mask(condition) {
            return Err(Refusal::inconsistent());
        }

        let node = emission.node(condition)?;
        let (mask, polarity) = match matches!(node.expr, Expr::Compare { .. }) {
            true => self.comparison_mask(lowering, node)?,
            false => (self.vector_of(lowering, condition)?, Polarity::Direct),
        };

        let arms = match polarity {
            Polarity::Direct => vec![mask, taken, otherwise],
            Polarity::Inverted => vec![mask, otherwise, taken],
        };

        Ok(self.vector_call(shape, VectorOp::Select, arms, span))
    }

    /// The integer mask the node `id` computes, true where it holds.
    pub(super) fn mask_value(
        &mut self,
        lowering: &ChunkLowering<'_, '_>,
        id: ExprId,
    ) -> Result<HirExpr, Refusal> {
        let emission = lowering.emission;
        let span = emission.site.span;
        let node = emission.node(id)?;
        let mask_ty = emission.vector_type(id)?;

        match &node.expr {
            Expr::Compare { .. } => {
                let (mask, polarity) = self.comparison_mask(lowering, node)?;
                match polarity {
                    Polarity::Direct => Ok(mask),
                    Polarity::Inverted => Ok(self.bit_not(mask, &mask_ty, span)),
                }
            }
            Expr::MaskBinary { op, lhs, rhs } => {
                let lhs = self.vector_of(lowering, *lhs)?;
                let rhs = self.vector_of(lowering, *rhs)?;
                let join = match op {
                    MaskOp::And => BitOp::And,
                    MaskOp::Or => BitOp::Or,
                };
                Ok(self.bit(join, lhs, rhs, &mask_ty, span))
            }
            Expr::MaskNot { operand } => {
                let operand = self.vector_of(lowering, *operand)?;
                Ok(self.bit_not(operand, &mask_ty, span))
            }
            Expr::Load(_)
            | Expr::Invariant
            | Expr::Induction
            | Expr::Accumulator(_)
            | Expr::Temp(_)
            | Expr::Unary { .. }
            | Expr::Binary { .. }
            | Expr::Select { .. }
            | Expr::Convert { .. }
            | Expr::Opaque(_) => Err(Refusal::inconsistent()),
        }
    }

    /// The mask of the comparison `comparison`, and whether it is true where
    /// the written relation holds.
    fn comparison_mask(
        &mut self,
        lowering: &ChunkLowering<'_, '_>,
        comparison: &Node,
    ) -> Result<(HirExpr, Polarity), Refusal> {
        let emission = lowering.emission;
        let Expr::Compare { op, lhs, rhs } = &comparison.expr else {
            return Err(Refusal::inconsistent());
        };

        let operands = emission.shape(comparison.lane)?;
        let lhs = self.vector_of(lowering, *lhs)?;
        let rhs = self.vector_of(lowering, *rhs)?;
        let (mask, polarity) = match op {
            CompareOp::Lt => (
                self.relation(operands, VectorOp::Lt, lhs, rhs),
                Polarity::Direct,
            ),
            CompareOp::Gt => (
                self.relation(operands, VectorOp::Gt, lhs, rhs),
                Polarity::Direct,
            ),
            CompareOp::Eq => (
                self.relation(operands, VectorOp::Eq, lhs, rhs),
                Polarity::Direct,
            ),
            CompareOp::Ne => (
                self.relation(operands, VectorOp::Eq, lhs, rhs),
                Polarity::Inverted,
            ),
            // An integer `a <= b` is the negation of `a > b`, so one comparison
            // and swapped arms do the work of two comparisons and an `or`. A
            // float cannot: a NaN makes `a > b` false and `a <= b` false too.
            CompareOp::Le => match comparison.lane.is_float() {
                true => (
                    self.either(operands, VectorOp::Lt, lhs, rhs),
                    Polarity::Direct,
                ),
                false => (
                    self.relation(operands, VectorOp::Gt, lhs, rhs),
                    Polarity::Inverted,
                ),
            },
            CompareOp::Ge => match comparison.lane.is_float() {
                true => (
                    self.either(operands, VectorOp::Gt, lhs, rhs),
                    Polarity::Direct,
                ),
                false => (
                    self.relation(operands, VectorOp::Lt, lhs, rhs),
                    Polarity::Inverted,
                ),
            },
        };
        Ok((mask, polarity))
    }

    /// `lhs <relation> rhs` as the builtin's integer mask.
    fn relation(
        &mut self,
        operands: VectorShape,
        relation: VectorOp,
        lhs: HirExpr,
        rhs: HirExpr,
    ) -> HirExpr {
        let span = lhs.span;
        self.vector_call(operands, relation, vec![lhs, rhs], span)
    }

    /// `lhs <relation> rhs  |  lhs == rhs` — the non-strict relation.
    fn either(
        &mut self,
        operands: VectorShape,
        relation: VectorOp,
        lhs: HirExpr,
        rhs: HirExpr,
    ) -> HirExpr {
        let span = lhs.span;
        let mask_ty = operands.integer_mask().vec();
        let strict = self.relation(operands, relation, lhs.clone(), rhs.clone());
        let equal = self.relation(operands, VectorOp::Eq, lhs, rhs);
        self.bit(BitOp::Or, strict, equal, &mask_ty, span)
    }
}
