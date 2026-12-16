//! The HIR the fold is written as.
//!
//! Entry: a dividend [`super::divisor::MersenneDivisor`] has admitted, in the
//! integer type of the `%` it replaces. Exit: `(s - (s >= M ? M : 0)) & M` with
//! `s = (x & M) + (x >>> k)`, every synthesised node carrying a fresh id, an
//! inherited span and the signedness of the operand type.
//!
//! The outer mask changes no value, since the difference is already below `M`.
//! It states, in a form the back end reads, that the result has no bit above
//! the divisor's width: without it the value the fold yields is not visibly
//! non-negative, and a later remainder by a runtime divisor stays the signed
//! instruction.

use axle_diagnostics::Span;
use axle_hir_core::ops::{ArithOp, BitOp, CmpOp};
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::{ArithOverflow, OverflowSafety};

use axle_hir::build::{refresh_subtree_ids, NodeBuilder};
use axle_hir::expr::{
    HirArithBinary, HirBitBinary, HirCmpBinary, HirConditional, HirExpr, HirExprKind,
};
use axle_hir::program::NodeIdAllocator;

use super::divisor::MersenneDivisor;

/// Builds the fold for one `%` site.
pub(super) struct MersenneFold<'a> {
    pub(super) ids: &'a mut NodeIdAllocator,
    pub(super) span: Span,
    pub(super) ty: HirType,
    pub(super) divisor: MersenneDivisor,
}

impl NodeBuilder for MersenneFold<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl MersenneFold<'_> {
    /// `x % M` for a dividend the divisor admitted. The dividend and the sum are
    /// each read twice (counted by [`super::dividend::DIVIDEND_EVALUATIONS`]), and
    /// every second read is a copy owning fresh node ids.
    pub(super) fn build(&mut self, dividend: HirExpr) -> HirExpr {
        let mut high_source = dividend.clone();
        refresh_subtree_ids(&mut high_source, self.ids);
        let low = self.bit(BitOp::And, dividend, self.divisor.value());
        let high = self.bit(BitOp::Ushr, high_source, i128::from(self.divisor.shift()));
        let sum = self.arith(ArithOp::Add, low, high);
        let mut compared = sum.clone();
        refresh_subtree_ids(&mut compared, self.ids);
        let reached = self.compare_with_divisor(compared);
        let correction = self.correction(reached);
        let difference = self.arith(ArithOp::Sub, sum, correction);
        self.bit(BitOp::And, difference, self.divisor.value())
    }

    fn literal(&mut self, value: i128) -> HirExpr {
        self.build_expr(self.span, self.ty.clone(), HirExprKind::IntLiteral(value))
    }

    fn bit(&mut self, op: BitOp, lhs: HirExpr, operand: i128) -> HirExpr {
        let rhs = self.literal(operand);
        let payload = HirBitBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            signedness: self.signedness(),
        };
        self.build_expr(self.span, self.ty.clone(), HirExprKind::BitBinary(payload))
    }

    /// A `+` or `-` of the fold, always wrapping: the fold sums two bit-fields of
    /// a pattern and subtracts a correction, an algorithm defined modulo the
    /// width whatever the source's `%` would do with the intermediate. The sum is
    /// not claimed exact: for a signed type and a divisor whose width is one bit
    /// under the type's, it can reach the type's sign bit.
    fn arith(&mut self, op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        let payload = HirArithBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: self.ty.clone(),
            signedness: self.signedness(),
            div: Default::default(),
            exactness: OverflowSafety::of(ArithOverflow::Wrapping),
        };
        self.build_expr(
            self.span,
            self.ty.clone(),
            HirExprKind::ArithBinary(payload),
        )
    }

    /// `sum >= M`.
    fn compare_with_divisor(&mut self, sum: HirExpr) -> HirExpr {
        let divisor = self.literal(self.divisor.value());
        let payload = HirCmpBinary {
            op: CmpOp::GreaterEq,
            lhs: Box::new(sum),
            rhs: Box::new(divisor),
            unified_ty: self.ty.clone(),
            signedness: self.signedness(),
        };
        self.build_expr(self.span, HirType::Bool, HirExprKind::CmpBinary(payload))
    }

    /// `reached ? M : 0`: what the single conditional subtract takes off.
    fn correction(&mut self, reached: HirExpr) -> HirExpr {
        let then_expr = self.literal(self.divisor.value());
        let else_expr = self.literal(0);
        let payload = HirConditional {
            cond: Box::new(reached),
            then_expr: Box::new(then_expr),
            else_expr: Box::new(else_expr),
        };
        self.build_expr(self.span, self.ty.clone(), HirExprKind::Ternary(payload))
    }

    fn signedness(&self) -> ScalarSignedness {
        self.ty.scalar_signedness()
    }
}
