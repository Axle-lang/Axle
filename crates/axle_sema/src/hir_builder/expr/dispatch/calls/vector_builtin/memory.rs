//! `Tx<L>.load(buf, i)` and `.store(buf, i, v)` — typed `<NxT>`
//! memory access at `&buf[i]`. `buf` must be `elem[]` / `elem[N]`,
//! `i` must be an integer scalar. `store` additionally requires
//! `v: Vec<elem, lanes>`.

use super::shape::{check_array_buf_arg, check_integer_index_arg, type_matches_vec, vec_hir_ty};
use super::{make_vec_call, LowerCtx, SemanticError};
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirType, VectorElem, VectorOp};

pub(super) fn build_load(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = elem.vec_type_name(lanes);
    if args.len() != 2 {
        ctx.err(SemanticError::vector_method_arity(
            &ty_str,
            "load",
            2,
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
    check_array_buf_arg(ctx, &hir_args[0], elem, "load", &ty_str, span);
    check_integer_index_arg(ctx, &hir_args[1], "load", &ty_str, span);
    make_vec_call(ctx, elem, lanes, VectorOp::Load, hir_args, span)
}

pub(super) fn build_store(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = elem.vec_type_name(lanes);
    if args.len() != 3 {
        ctx.err(SemanticError::vector_method_arity(
            &ty_str,
            "store",
            3,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    }
    let hir_args: Vec<HirExpr> = args
        .iter()
        .map(|a| crate::hir_builder::expr::convert_expression(ctx, a))
        .collect();
    check_array_buf_arg(ctx, &hir_args[0], elem, "store", &ty_str, span);
    check_integer_index_arg(ctx, &hir_args[1], "store", &ty_str, span);
    if !type_matches_vec(&hir_args[2].ty, elem, lanes) {
        ctx.err(SemanticError::vector_method_arg_type(
            &ty_str,
            "store",
            &ty_str,
            &ctx.pretty_type(&hir_args[2].ty),
            span,
        ));
    }
    make_vec_call(ctx, elem, lanes, VectorOp::Store, hir_args, span)
}
