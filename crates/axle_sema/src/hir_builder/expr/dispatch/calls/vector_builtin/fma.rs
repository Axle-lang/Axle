//! `Tx<L>.fma(a, b, c)` — fused multiply-add. Float-only (E0718).

use super::shape::{type_matches_vec, vec_hir_ty};
use super::{make_vec_call, LowerCtx, SemanticError};
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, VectorElem, VectorOp};

pub(super) fn build_fma(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = elem.vec_type_name(lanes);
    if !elem.is_float() {
        ctx.err(SemanticError::vector_op_requires_float(
            &ty_str, "fma", span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, vec_hir_ty(elem, lanes));
    }
    if args.len() != 3 {
        ctx.err(SemanticError::vector_method_arity(
            &ty_str,
            "fma",
            3,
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
        if !type_matches_vec(&a.ty, elem, lanes) {
            ctx.err(SemanticError::vector_method_arg_type(
                &ty_str,
                "fma",
                &ty_str,
                &ctx.pretty_type(&a.ty),
                span,
            ));
        }
    }
    make_vec_call(ctx, elem, lanes, VectorOp::Fma, hir_args, span)
}
