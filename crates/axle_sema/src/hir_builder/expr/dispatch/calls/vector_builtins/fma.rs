//! `Tx<L>.fma(a, b, c)` — fused multiply-add. Float-only (E0718).

use super::{make_vec_call, LowerCtx, SemanticError};
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, VectorOp, VectorShape};

pub(super) fn build_fma(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let op = VectorOp::Fma;
    let ty_name = shape.name();
    if !shape.elem.is_float() {
        ctx.err(SemanticError::vector_op_requires_float(
            &ty_name,
            op.method_name(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, shape.vec());
    }
    if args.len() != 3 {
        ctx.err(SemanticError::vector_method_arity(
            &ty_name,
            op.method_name(),
            3,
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
    for a in &hir_args {
        if !shape.matches_vec(&a.ty) {
            ctx.err(SemanticError::vector_method_arg_type(
                &ty_name,
                op.method_name(),
                &ty_name,
                &ctx.pretty_type(&a.ty),
                span,
            ));
        }
    }
    make_vec_call(ctx, shape, op, hir_args, span)
}
