//! `Tx<L>.sum(v)` / `.max(v)` / `.min(v)` — horizontal reductions.
//!
//! Single `Vec<elem, lanes>` arg, reduces to a scalar of the lane
//! type. The user-facing instance form `v.sum()` is not yet wired
//! (would need receiver-typed dispatch on `HirType::Vec` in
//! `method.rs`'s primitive branch); today only the static
//! `f32x8.sum(v)` form reaches us.

use super::shape::{type_matches_vec, vec_hir_ty};
use super::{make_vec_call, LowerCtx, SemanticError};
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, VectorElem, VectorOp};

pub(super) fn build_reduce(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    op: VectorOp,
    op_name: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = elem.vec_type_name(lanes);
    if args.len() != 1 {
        ctx.err(SemanticError::vector_method_arity(
            &ty_str,
            op_name,
            1,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        // Recovery type is the lane scalar (the op's actual result).
        return ctx.make_error(span, elem.to_hir_type());
    }
    let arg = crate::hir_builder::expr::convert_expression(ctx, &args[0]);
    if !type_matches_vec(&arg.ty, elem, lanes) {
        ctx.err(SemanticError::vector_method_arg_type(
            &ty_str,
            op_name,
            &ty_str,
            &ctx.pretty_type(&arg.ty),
            span,
        ));
    }
    // Reserved so the unused-import lint doesn't trip when arg
    // validation drops `vec_hir_ty` references downstream.
    let _ = vec_hir_ty;
    make_vec_call(ctx, elem, lanes, op, vec![arg], span)
}
