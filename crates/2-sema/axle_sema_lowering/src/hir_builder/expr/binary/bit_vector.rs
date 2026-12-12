//! Bitwise and shift operators over integer-lane SIMD vectors: `& | ^` and
//! `<< >> >>>` when either operand is a `Vec`.
//!
//! Shared by the stand-alone operator ([`super::bit::check`]) and the compound
//! `v &= w` / `v >>= n`, so the two spellings cannot admit different programs.
//!
//! Entry: `lhs_ty` is the left operand's type (the slot's, for a compound
//! assignment) and `rhs` the lowered right operand. Exit: the operands are
//! scalar and the caller's scalar rule applies; or the right operand comes back
//! in the shape codegen reads — the left operand's own `Vec` — or a diagnostic
//! has been emitted.
//!
//! The rule is vector arithmetic's (no broadcasting, no reinterpreting) with one
//! allowance: a shift count may be a scalar of the lane type, because a uniform
//! count is what almost every shift is. The count is broadcast into a `Splat`
//! here, so codegen never meets a scalar beside a vector and never decides how
//! to widen one.

use axle_diagnostics::Span;
use axle_hir_core::ops::BitOp;
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::VectorShape;

use axle_hir::expr::HirExpr;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::vector_builtins;
use crate::hir_builder::expr::leaves::literals;

/// What the vector rule made of a bitwise operator's operands.
pub(crate) enum VectorBitOperands {
    /// Neither operand is a vector: the scalar rule decides.
    Scalar(HirExpr),
    /// Admitted; carries the right operand as codegen reads it.
    Accepted(HirExpr),
    /// Refused, with the diagnostic already emitted; carries the right operand
    /// so the recovery node keeps its subtree.
    Rejected(HirExpr),
}

/// Apply the vector rule to `lhs_ty op rhs`.
///
/// An operand already diagnosed upstream (`Unit` / `Error`) is admitted
/// unchanged, so a vector beside it does not add a second report.
pub(crate) fn check_operands(
    ctx: &mut LowerCtx,
    op: BitOp,
    lhs_ty: &HirType,
    rhs: HirExpr,
    span: Span,
) -> VectorBitOperands {
    let lhs_shape = VectorShape::from_vec_type(lhs_ty);
    let rhs_is_vector = matches!(rhs.ty, HirType::Vec { .. });
    if lhs_shape.is_none() && !rhs_is_vector {
        return VectorBitOperands::Scalar(rhs);
    }
    if lhs_ty.is_deferred() || rhs.ty.is_deferred() {
        return VectorBitOperands::Accepted(rhs);
    }
    // A vector on the right of a scalar: the result would have to be the
    // vector, which is broadcasting the left side — refused like `1 + v`.
    let Some(shape) = lhs_shape else {
        report_shape_mismatch(ctx, lhs_ty, &rhs.ty, span);
        return VectorBitOperands::Rejected(rhs);
    };
    if !shape.elem.is_integer() {
        let (lhs_p, rhs_p) = (ctx.pretty_type(lhs_ty), ctx.pretty_type(&rhs.ty));
        ctx.err(SemanticError::bitwise_non_integer(&lhs_p, &rhs_p, span));
        return VectorBitOperands::Rejected(rhs);
    }
    if rhs_is_vector {
        if shape.matches_vec(&rhs.ty) {
            return VectorBitOperands::Accepted(rhs);
        }
        report_shape_mismatch(ctx, lhs_ty, &rhs.ty, span);
        return VectorBitOperands::Rejected(rhs);
    }
    match op {
        BitOp::And | BitOp::Or | BitOp::Xor => {
            report_shape_mismatch(ctx, lhs_ty, &rhs.ty, span);
            VectorBitOperands::Rejected(rhs)
        }
        BitOp::Shl | BitOp::Shr | BitOp::Ushr => broadcast_count(ctx, shape, rhs, span),
    }
}

/// A scalar shift count on a `shape` vector, checked against the lane and
/// broadcast into a `Splat` of that shape.
///
/// The count reaching here is already confined to the lane width by
/// [`super::shift_count`], which runs before the shape rule precisely so that
/// the count a lane shifts by is decided once for both spellings — and so a
/// `-1` or a `32` on an `i32x8` is reported as the out-of-range count it is
/// rather than as a type mismatch. A non-literal count must already be the
/// lane type: it is applied to every lane, and the lane type is what a lane
/// argument takes everywhere else (`splat`, the literal constructor).
fn broadcast_count(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    mut count: HirExpr,
    span: Span,
) -> VectorBitOperands {
    let lane = shape.elem.to_hir_type();
    literals::adopt_literal_type(&mut count, &lane);
    if count.ty != lane {
        let found = ctx.pretty_type(&count.ty);
        ctx.err(SemanticError::vector_shift_count_type(
            &shape.name(),
            shape.elem.name(),
            &found,
            span,
        ));
        return VectorBitOperands::Rejected(count);
    }
    VectorBitOperands::Accepted(vector_builtins::splat_lane_scalar(ctx, shape, count, span))
}

fn report_shape_mismatch(ctx: &mut LowerCtx, lhs: &HirType, rhs: &HirType, span: Span) {
    let (lhs_p, rhs_p) = (ctx.pretty_type(lhs), ctx.pretty_type(rhs));
    ctx.err(SemanticError::vector_bitwise_shape_mismatch(
        &lhs_p, &rhs_p, span,
    ));
}
