//! `Tx<L>.sum(v)` / `.max(v)` / `.min(v)` — horizontal reductions.
//!
//! Single `Vec<elem, lanes>` arg, reduces to a scalar of the lane
//! type. The user-facing instance form `v.sum()` is not yet wired
//! (would need receiver-typed dispatch on `HirType::Vec` in
//! `method.rs`'s primitive branch); today only the static
//! `f32x8.sum(v)` form reaches us.

use super::{make_vec_call, LowerCtx, SemanticError};
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, VectorOp, VectorShape};

pub(super) fn build_reduce(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    op: VectorOp,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    debug_assert!(
        matches!(op, VectorOp::Sum | VectorOp::Max | VectorOp::Min),
        "build_reduce only handles Sum / Max / Min, got {:?}",
        op,
    );
    let ty_name = shape.name();
    if args.len() != 1 {
        ctx.err(SemanticError::vector_method_arity(
            &ty_name,
            op.method_name(),
            1,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, shape.elem.to_hir_type());
    }
    let arg = crate::hir_builder::expr::convert_expression(ctx, &args[0]);
    if !shape.matches_vec(&arg.ty) {
        ctx.err(SemanticError::vector_method_arg_type(
            &ty_name,
            op.method_name(),
            &ty_name,
            &ctx.pretty_type(&arg.ty),
            span,
        ));
    }
    make_vec_call(ctx, shape, op, vec![arg], span)
}
