//! A select over a comparison: `cond ? taken : otherwise` over `lanes` lanes.
//!
//! Entry: the comparison node and the two vector arms already built. Exit: one
//! `Select` call whose mask the comparison produced. The vector builtins have
//! `eq`, `lt` and `gt`; the other three relations are their exact compositions:
//!
//! | relation | mask | note |
//! |---|---|---|
//! | `<` `>` `==` | the builtin | |
//! | `<=` `>=` | `lt \| eq`, `gt \| eq` | a NaN lane is false in both halves, as in the scalar compare |
//! | `!=` | `eq`, arms swapped | a NaN lane is not equal, so it takes the `!=` arm |

use axle_hir_core::ops::BitOp;
use axle_hir_core::vector::{VectorOp, VectorShape};

use axle_hir::expr::HirExpr;

use axle_sema_kernel::vectorize::{CompareOp, Expr, ExprId};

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
        let comparison = emission.node(condition)?;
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

        let arms = match polarity {
            Polarity::Direct => vec![mask, taken, otherwise],
            Polarity::Inverted => vec![mask, otherwise, taken],
        };

        Ok(self.vector_call(shape, VectorOp::Select, arms, span))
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
