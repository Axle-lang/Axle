//! `Tx<L>.load(buf, i)` — typed `<NxT>` memory load at `&buf[i]`.
//! `buf` must be `elem[]` / `elem[N]`, `i` an integer scalar. The
//! matching store is the instance form `v.store(buf, i)`, validated in
//! `dispatch_vec_instance`.

use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, VectorOp, VectorShape};

use super::shape::{check_array_buf_arg, check_integer_index_arg};
use super::{make_vec_call, LowerCtx, SemanticError};
use crate::hir_builder::expr;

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
        .map(|a| expr::convert_expression(ctx, a))
        .collect();
    let buf_ok = check_array_buf_arg(ctx, &hir_args[0], shape, op, span);
    let idx_ok = check_integer_index_arg(ctx, &hir_args[1], shape, op, span);
    if !buf_ok || !idx_ok {
        return ctx.make_error(span, shape.vec());
    }
    make_vec_call(ctx, shape, op, hir_args, span)
}
