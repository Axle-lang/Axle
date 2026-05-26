//! `Tx<L>.select(mask, a, b)` and `.shuffle(v, indices)` — lane
//! blending and permutation.

use super::shape::check_shuffle_indices_arg;
use super::{make_vec_call, LowerCtx, SemanticError};
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, VectorOp, VectorShape};

/// Per-operand role names for `select` diagnostics — `a` and `b`
/// (the two value vectors that the mask blends between).
const SELECT_A_ROLE: &str = "select (a)";
const SELECT_B_ROLE: &str = "select (b)";

/// `Tx<L>.select(mask, a, b)` — masked blend.
/// - `mask` must be an integer-lane vector matching `lanes` count and
///   bit-width of `elem` (`f32` ↔ `i32` mask, `f64` ↔ `i64`, …).
/// - `a` / `b` both `Vec<elem, lanes>`.
pub(super) fn build_select(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let op = VectorOp::Select;
    if args.len() != 3 {
        ctx.err(SemanticError::vector_method_arity(
            &shape.name(),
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
    let mask_shape = shape.integer_mask();
    if !mask_shape.matches_vec(&hir_args[0].ty) {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            op.method_name(),
            &mask_shape.name(),
            &ctx.pretty_type(&hir_args[0].ty),
            span,
        ));
    }
    for (i, a) in hir_args.iter().enumerate().skip(1) {
        if !shape.matches_vec(&a.ty) {
            let role = if i == 1 { SELECT_A_ROLE } else { SELECT_B_ROLE };
            ctx.err(SemanticError::vector_method_arg_type(
                &shape.name(),
                role,
                &shape.name(),
                &ctx.pretty_type(&a.ty),
                span,
            ));
        }
    }
    make_vec_call(ctx, shape, op, hir_args, span)
}

/// `Tx<L>.shuffle(v, indices)` — permute lanes by a compile-time
/// `i32[lanes]` index array. Per-entry range check is deferred until
/// int-eval extends to array literals.
pub(super) fn build_shuffle(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let op = VectorOp::Shuffle;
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
    if !shape.matches_vec(&hir_args[0].ty) {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            op.method_name(),
            &shape.name(),
            &ctx.pretty_type(&hir_args[0].ty),
            span,
        ));
    }
    check_shuffle_indices_arg(ctx, &hir_args[1], shape, span);
    make_vec_call(ctx, shape, op, hir_args, span)
}
