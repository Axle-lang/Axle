//! The operator of a constant fold and its operands, brought to one type.
//!
//! Pipeline role: the first step of a binary fold (`global_const_fold`).
//! Entry: two folded operands, neither of them poison. Exit: both values held
//! at one type, or the pair of types that cannot meet, reported as one
//! diagnostic about the operator.
//!
//! Two operands meet the way two locals of their types do: the language's own
//! join ([`join_numeric`]) names the common type, so a constant adds an `i32`
//! to an `i64` at `i64` and refuses a `u32` beside an `i32` exactly where a
//! `let` does.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::expression::BinaryOp;
use axle_hir::program::HirConstValue;

use super::folded_const::FoldedConst;
use crate::assignability::{join_numeric, NumericJoin};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// Where an operator is written: the constant being declared, the operator and
/// its span, which is what every diagnostic of the fold names.
#[derive(Clone, Copy)]
pub(super) struct OperatorSite<'a> {
    pub(super) name: &'a str,
    pub(super) op: &'a BinaryOp,
    pub(super) span: Span,
}

/// The two operand values of one operator, once they share a type.
pub(super) struct OperandPair<T> {
    pub(super) lhs: T,
    pub(super) rhs: T,
}

/// Two operand values at the one type they meet at.
pub(super) struct MetOperands {
    pub(super) ty: HirType,
    pub(super) lhs: HirConstValue,
    pub(super) rhs: HirConstValue,
}

/// The types of two operands that have no common type.
pub(super) struct OperandMismatch {
    pub(super) lhs: HirType,
    pub(super) rhs: HirType,
}

impl MetOperands {
    /// Bring `lhs` and `rhs` to their common type.
    pub(super) fn of(lhs: FoldedConst, rhs: FoldedConst) -> Result<Self, OperandMismatch> {
        if lhs.ty == rhs.ty {
            return Ok(Self {
                ty: lhs.ty,
                lhs: lhs.value,
                rhs: rhs.value,
            });
        }
        match join_numeric(&lhs.ty, &rhs.ty) {
            NumericJoin::Ok(ty) => Ok(Self {
                lhs: lhs.converted_to(&ty).value,
                rhs: rhs.converted_to(&ty).value,
                ty,
            }),
            NumericJoin::SignednessMismatch | NumericJoin::NotNumeric => Err(OperandMismatch {
                lhs: lhs.ty,
                rhs: rhs.ty,
            }),
        }
    }
}

impl OperandMismatch {
    /// Report the pair as one diagnostic naming the operator between them.
    pub(super) fn report(self, ctx: &mut LowerCtx, site: OperatorSite) {
        let lhs = ctx.pretty_type(&self.lhs);
        let rhs = ctx.pretty_type(&self.rhs);
        ctx.err(SemanticError::const_operand_mismatch(
            site.name,
            site.op.symbol(),
            &lhs,
            &rhs,
            site.span,
        ));
    }
}
