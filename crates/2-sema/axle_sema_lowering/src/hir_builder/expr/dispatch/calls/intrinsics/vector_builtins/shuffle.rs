//! `v.shuffle(indices)` and `a.shuffle(b, indices)` — lanes picked by a
//! constant index array.
//!
//! One source whose index count equals its lane count is the lane permute
//! `Shuffle`. Every other form is `Permute { lanes }`: a second vector, whose
//! lanes the indices reach from `a`'s lane count on, or a count other than the
//! receiver's — which is how a vector is split in halves, two are joined, or
//! lanes are interleaved. The index count is the result's lane count, so it
//! must land on a shape a program can name.
//!
//! The indices become a `LiteralConstruct` of `i32` lanes: LLVM's
//! `shufflevector` takes its mask as a constant vector, never as the array the
//! source wrote.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};

use axle_hir::expr::{HirExpr, HirExprKind};

use super::arguments::helpers::{check_vec_operands, expect_arity};
use super::arguments::shape::check_shuffle_indices_arg;
use super::{make_vec_call, LowerCtx, SemanticError};

/// `recv.shuffle(extra…)`.
pub(super) fn build_shuffle(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    recv: HirExpr,
    extra: Vec<HirExpr>,
    span: Span,
) -> HirExpr {
    let op = VectorOp::Shuffle;
    let wanted = if extra.len() >= 2 { 2 } else { 1 };
    if !expect_arity(ctx, shape, op, &extra, wanted, span) {
        return ctx.make_error(span, shape.vec());
    }
    let mut extra = extra.into_iter();
    let (second, indices) = match (extra.next(), extra.next()) {
        (Some(b), Some(indices)) => (Some(b), indices),
        (Some(indices), None) => (None, indices),
        // `expect_arity` refused an empty argument list above.
        (None, _) => return ctx.make_error(span, shape.vec()),
    };
    if let Some(b) = &second {
        if !check_vec_operands(ctx, shape, op, std::slice::from_ref(b), span) {
            return ctx.make_error(span, shape.vec());
        }
    }
    let bound = if second.is_some() {
        shape.lanes * 2
    } else {
        shape.lanes
    };
    let mask_span = indices.span;
    let Some(values) = check_shuffle_indices_arg(ctx, &indices, shape, bound, span) else {
        return ctx.make_error(span, shape.vec());
    };
    let count = values.len();
    // A count past `u32` saturates to a width no vector has, so it is refused
    // below with the others rather than wrapped into a small, legal one.
    let lanes = u32::try_from(count).unwrap_or(u32::MAX);
    let result = VectorShape::new(shape.elem, lanes);
    if !result.is_representable() {
        ctx.err(SemanticError::vector_shuffle_result_shape(
            &shape.name(),
            count,
            &result.name(),
            span,
        ));
        return ctx.make_error(span, shape.vec());
    }
    let mask_args: Vec<HirExpr> = values
        .into_iter()
        .map(|v| ctx.make_expr(mask_span, HirType::I32, HirExprKind::IntLiteral(v)))
        .collect();
    let mask = make_vec_call(
        ctx,
        VectorShape::new(VectorElem::I32, result.lanes),
        VectorOp::LiteralConstruct,
        mask_args,
        mask_span,
    );
    let permute = VectorOp::Permute {
        lanes: result.lanes,
    };
    let (op, args) = match second {
        None if result.lanes == shape.lanes => (op, vec![recv, mask]),
        None => (permute, vec![recv, mask]),
        Some(b) => (permute, vec![recv, b, mask]),
    };
    make_vec_call(ctx, shape, op, args, span)
}
