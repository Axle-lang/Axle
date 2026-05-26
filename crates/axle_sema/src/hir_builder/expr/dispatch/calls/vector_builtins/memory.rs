//! `Tx<L>.load(buf, i)` and `.store(buf, i, v)` — typed `<NxT>`
//! memory access at `&buf[i]`. `buf` must be `elem[]` / `elem[N]`,
//! `i` must be an integer scalar. `store` additionally requires
//! `v: Vec<elem, lanes>`.

use super::shape::{check_array_buf_arg, check_integer_index_arg};
use super::{make_vec_call, LowerCtx, SemanticError};
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirType, VectorOp, VectorShape};

pub(super) fn build_load(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let op = VectorOp::Load;
    if args.len() != 2 {
        ctx.err(SemanticError::vector_method_arity(
            &shape.name(),
            op.method_name(),
            2,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, shape.vec());
    }
    let hir_args: Vec<HirExpr> = args
        .iter()
        .map(|a| crate::hir_builder::expr::convert_expression(ctx, a))
        .collect();
    check_array_buf_arg(ctx, &hir_args[0], shape, op, span);
    check_integer_index_arg(ctx, &hir_args[1], shape, op, span);
    make_vec_call(ctx, shape, op, hir_args, span)
}

pub(super) fn build_store(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let op = VectorOp::Store;
    if args.len() != 3 {
        ctx.err(SemanticError::vector_method_arity(
            &shape.name(),
            op.method_name(),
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
    check_array_buf_arg(ctx, &hir_args[0], shape, op, span);
    check_integer_index_arg(ctx, &hir_args[1], shape, op, span);
    if !shape.matches_vec(&hir_args[2].ty) {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            op.method_name(),
            &shape.name(),
            &ctx.pretty_type(&hir_args[2].ty),
            span,
        ));
    }
    make_vec_call(ctx, shape, op, hir_args, span)
}
