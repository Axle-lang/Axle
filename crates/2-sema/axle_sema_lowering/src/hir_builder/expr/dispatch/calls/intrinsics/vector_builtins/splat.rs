//! Lane-broadcast factories: `Splat` and `LiteralConstruct`.

use axle_diagnostics::Span;
use axle_hir_core::vector::{VectorOp, VectorShape};

use axle_ast::expression::Expression as AstExpression;
use axle_hir::expr::HirExpr;

use super::arguments::shape::{adopt_lane_literal, type_matches_scalar};
use super::{make_vec_call, LowerCtx, SemanticError};
use crate::hir_builder::expr;

/// `Tx<L>.splat(v)` — 1 scalar arg of element type.
pub(super) fn build_splat(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let op = VectorOp::Splat;
    if args.len() != 1 {
        ctx.err(SemanticError::vector_method_arity(
            &shape.name(),
            op.method_name(),
            1,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, shape.vec());
    }
    let mut arg = expr::convert_expression(ctx, &args[0]);
    adopt_lane_literal(&mut arg, shape.elem);
    if !type_matches_scalar(&arg.ty, shape.elem) {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            op.method_name(),
            shape.elem.name(),
            &ctx.pretty_type(&arg.ty),
            span,
        ));
        return ctx.make_error(span, shape.vec());
    }
    make_vec_call(ctx, shape, op, vec![arg], span)
}

/// Broadcast an already-lowered lane scalar to every lane: the node a vector
/// shift builds from a scalar count. The caller has checked `value` against
/// the lane type; minting the call through [`make_vec_call`] is what keeps it
/// the same node `Tx<L>.splat(v)` produces.
pub(crate) fn splat_lane_scalar(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    value: HirExpr,
    span: Span,
) -> HirExpr {
    make_vec_call(ctx, shape, VectorOp::Splat, vec![value], span)
}

/// `Tx<L>(v0, v1, …, v{L-1})` — literal-list constructor. Exactly
/// `lanes` args, each of the lane scalar type.
pub(super) fn build_literal_construct(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let op = VectorOp::LiteralConstruct;
    if u32::try_from(args.len()).ok() != Some(shape.lanes) {
        ctx.err(SemanticError::vector_literal_lane_mismatch(
            &shape.name(),
            shape.lanes,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, shape.vec());
    }
    let mut hir_args: Vec<HirExpr> = args
        .iter()
        .map(|a| expr::convert_expression(ctx, a))
        .collect();
    for a in &mut hir_args {
        adopt_lane_literal(a, shape.elem);
    }
    let mut all_ok = true;
    for a in &hir_args {
        if !type_matches_scalar(&a.ty, shape.elem) {
            ctx.err(SemanticError::vector_method_arg_type(
                &shape.name(),
                op.method_name(),
                shape.elem.name(),
                &ctx.pretty_type(&a.ty),
                span,
            ));
            all_ok = false;
        }
    }
    if !all_ok {
        return ctx.make_error(span, shape.vec());
    }
    make_vec_call(ctx, shape, op, hir_args, span)
}
