//! Bitwise / shift operators: `& | ^ << >> >>>`.
//!
//! Both operands must be integer types, or integer-lane vectors under the rule
//! in [`super::bit_vector`]. Floats, booleans, strings, pointers — all rejected
//! with E0001 so codegen's `ops::bit` (which assumes an integer or an
//! integer-lane vector) can't crash on an ill-typed operand. Already-errored
//! subtrees (`Unit` / `Error`) pass through without a duplicate diagnostic.

use axle_diagnostics::Span;
use axle_hir_core::ops::BitOp;
use axle_hir_core::ty::{HirType, NumericJoin, ScalarSignedness};

use axle_hir::expr::{HirBitBinary, HirExpr, HirExprKind};

use super::bit_vector::{self, VectorBitOperands};
use super::shift_count;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::literals;

pub(crate) fn check(
    ctx: &mut LowerCtx,
    op: BitOp,
    mut lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    // The count a shift shifts by is that count confined to the shifted
    // width, and it is confined before the shape rule so the one scalar mask
    // also serves the count a vector shift broadcasts.
    let rhs = if op.is_shift() {
        shift_count::confine(ctx, &lhs.ty, rhs, span)
    } else {
        rhs
    };
    // A vector result takes the left operand's shape: no promotion joins two
    // vectors, and a shift count never widens what it shifts.
    let mut rhs = match bit_vector::check_operands(ctx, op, &lhs.ty, rhs, span) {
        VectorBitOperands::Scalar(rhs) => rhs,
        VectorBitOperands::Accepted(rhs) => {
            let ty = lhs.ty.clone();
            return build(ctx, op, ty, lhs, rhs, span);
        }
        VectorBitOperands::Rejected(rhs) => return build(ctx, op, HirType::Error, lhs, rhs, span),
    };
    // A shift count is not joined with the shifted value, so it keeps the type
    // it has unless it is a literal: `confine` has already held a literal
    // inside the value's width, which any integer type holds, so reading it in
    // the shifted type changes no answer and spares the count a conversion.
    match op {
        BitOp::And | BitOp::Or | BitOp::Xor => {
            super::adopt_shifted_literal_width(&mut lhs, &mut rhs);
            super::adopt_unsigned_literal_type(&mut lhs, &mut rhs);
        }
        BitOp::Shl | BitOp::Shr | BitOp::Ushr => {
            literals::adopt_literal_type(&mut rhs, &lhs.ty);
        }
    }
    if !(lhs.ty.is_integer() || lhs.ty.is_deferred())
        || !(rhs.ty.is_integer() || rhs.ty.is_deferred())
    {
        let lhs_p = ctx.pretty_type(&lhs.ty);
        let rhs_p = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::bitwise_non_integer(&lhs_p, &rhs_p, span));
    }
    // The stamp must be what codegen emits: `& | ^` widen the narrow operand
    // (`reconcile_bitop_widths`), so the result is the promoted type — `i8 & i64`
    // is `i64`, and `lhs.ty` would lie about that width. Shifts keep `lhs.ty`, and
    // the shift count is exempt from the signedness rule for the same reason:
    // `x << n` does not join its operands, so `u32 << i32` invents no reading.
    let ty = match op {
        BitOp::And | BitOp::Or | BitOp::Xor => match lhs.ty.join_numeric(&rhs.ty) {
            NumericJoin::Ok(t) => t,
            NumericJoin::SignednessMismatch => {
                super::report_signedness_mix(ctx, &lhs.ty, &rhs.ty, span);
                HirType::Error
            }
            NumericJoin::NotNumeric => lhs.ty.clone(),
        },
        BitOp::Shl | BitOp::Shr | BitOp::Ushr => lhs.ty.clone(),
    };
    build(ctx, op, ty, lhs, rhs, span)
}

pub(super) fn build(
    ctx: &mut LowerCtx,
    op: BitOp,
    ty: HirType,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    ctx.make_expr(
        span,
        ty,
        HirExprKind::BitBinary(HirBitBinary {
            // Refreshed by `hir_analyses::scalar_signedness` after every
            // transform; the default here is what an un-analysed tree means.
            signedness: ScalarSignedness::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }),
    )
}

#[cfg(test)]
#[path = "bit_tests.rs"]
mod tests;
