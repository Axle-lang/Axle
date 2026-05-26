//! `Tx<L>.eq(a, b)` — lane-wise equality dispatcher.
//!
//! Two vector operands, both of `Vec<elem, lanes>`. Returns the same
//! shape with `-1` (all-bits-set) in matching lanes, `0` elsewhere.
//! Codegen lowers via `icmp eq` (integer lanes) or `fcmp oeq` (float
//! lanes) followed by `sext` to the lane integer width — see
//! `axle_codegen::hir_codegen::vector_builtins::cmp`.

use super::{make_vec_call, LowerCtx, SemanticError};
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, VectorOp, VectorShape};

pub(super) fn build_eq(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let op = VectorOp::Eq;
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
    for arg in &hir_args {
        if !shape.matches_vec(&arg.ty) {
            ctx.err(SemanticError::vector_method_arg_type(
                &shape.name(),
                op.method_name(),
                &shape.name(),
                &ctx.pretty_type(&arg.ty),
                span,
            ));
        }
    }
    make_vec_call(ctx, shape, op, hir_args, span)
}
