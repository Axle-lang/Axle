//! Lane-broadcast factories: `Splat` and `LiteralConstruct`.

use super::shape::{type_matches_scalar, vec_hir_ty};
use super::{make_vec_call, LowerCtx, SemanticError};
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirType, VectorElem, VectorOp};

/// `Tx<L>.splat(v)` — 1 scalar arg of element type.
pub(super) fn build_splat(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = elem.vec_type_name(lanes);
    if args.len() != 1 {
        ctx.err(SemanticError::vector_method_arity(
            &ty_str,
            "splat",
            1,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, vec_hir_ty(elem, lanes));
    }
    let arg = crate::hir_builder::expr::convert_expression(ctx, &args[0]);
    if !type_matches_scalar(&arg.ty, elem) {
        ctx.err(SemanticError::vector_method_arg_type(
            &ty_str,
            "splat",
            elem.name(),
            &ctx.pretty_type(&arg.ty),
            span,
        ));
    }
    make_vec_call(ctx, elem, lanes, VectorOp::Splat, vec![arg], span)
}

/// `Tx<L>(v0, v1, …, v{L-1})` — literal-list constructor. Exactly
/// `lanes` args, each of the lane scalar type.
pub(super) fn build_literal_construct(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = elem.vec_type_name(lanes);
    if args.len() as u32 != lanes {
        ctx.err(SemanticError::vector_literal_lane_mismatch(
            &ty_str,
            lanes,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, vec_hir_ty(elem, lanes));
    }
    let hir_args: Vec<HirExpr> = args
        .iter()
        .map(|a| crate::hir_builder::expr::convert_expression(ctx, a))
        .collect();
    for a in &hir_args {
        if !type_matches_scalar(&a.ty, elem) {
            ctx.err(SemanticError::vector_method_arg_type(
                &ty_str,
                "literal",
                elem.name(),
                &ctx.pretty_type(&a.ty),
                span,
            ));
        }
    }
    let _ = HirType::Unit; // silence unused import if all paths use vec_hir_ty
    make_vec_call(ctx, elem, lanes, VectorOp::LiteralConstruct, hir_args, span)
}
