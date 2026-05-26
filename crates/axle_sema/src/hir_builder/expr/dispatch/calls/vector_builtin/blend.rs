//! `Tx<L>.select(mask, a, b)` and `.shuffle(v, indices)` — lane
//! blending and permutation.

use super::shape::{check_shuffle_indices_arg, integer_mask_elem, type_matches_vec, vec_hir_ty};
use super::{make_vec_call, LowerCtx, SemanticError};
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, VectorElem, VectorOp};

/// `Tx<L>.select(mask, a, b)` — masked blend.
/// - `mask` must be an integer-lane vector matching `lanes` count and
///   bit-width of `elem` (`f32` ↔ `i32` mask, `f64` ↔ `i64`, …).
/// - `a` / `b` both `Vec<elem, lanes>`.
pub(super) fn build_select(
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
            "select",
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
    let mask_elem_expected = integer_mask_elem(elem);
    let mask_ty_str = mask_elem_expected.vec_type_name(lanes);
    if !type_matches_vec(&hir_args[0].ty, mask_elem_expected, lanes) {
        ctx.err(SemanticError::vector_method_arg_type(
            &ty_str,
            "select",
            &mask_ty_str,
            &ctx.pretty_type(&hir_args[0].ty),
            span,
        ));
    }
    for (i, a) in hir_args.iter().enumerate().skip(1) {
        if !type_matches_vec(&a.ty, elem, lanes) {
            let role = if i == 1 { "select (a)" } else { "select (b)" };
            ctx.err(SemanticError::vector_method_arg_type(
                &ty_str,
                role,
                &ty_str,
                &ctx.pretty_type(&a.ty),
                span,
            ));
        }
    }
    make_vec_call(ctx, elem, lanes, VectorOp::Select, hir_args, span)
}

/// `Tx<L>.shuffle(v, indices)` — permute lanes by a compile-time
/// `i32[lanes]` index array. Per-entry range check is deferred until
/// int-eval extends to array literals.
pub(super) fn build_shuffle(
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
            "shuffle",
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
    if !type_matches_vec(&hir_args[0].ty, elem, lanes) {
        ctx.err(SemanticError::vector_method_arg_type(
            &ty_str,
            "shuffle",
            &ty_str,
            &ctx.pretty_type(&hir_args[0].ty),
            span,
        ));
    }
    check_shuffle_indices_arg(ctx, &hir_args[1], lanes, &ty_str, span);
    make_vec_call(ctx, elem, lanes, VectorOp::Shuffle, hir_args, span)
}
