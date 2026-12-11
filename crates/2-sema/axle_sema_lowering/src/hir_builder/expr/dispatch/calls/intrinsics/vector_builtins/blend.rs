//! `Tx<L>.select(mask, a, b)` — masked lane blend.

use axle_diagnostics::Span;
use axle_hir_core::vector::{VectorOp, VectorShape};

use axle_ast::expression::Expression as AstExpression;
use axle_hir::expr::HirExpr;

use super::{make_vec_call, LowerCtx, SemanticError};
use crate::hir_builder::expr;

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
        .map(|a| expr::convert_expression(ctx, a))
        .collect();
    let mask_shape = shape.integer_mask();
    let mut all_ok = true;
    if !mask_shape.matches_vec(&hir_args[0].ty) {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            op.method_name(),
            &mask_shape.name(),
            &ctx.pretty_type(&hir_args[0].ty),
            span,
        ));
        all_ok = false;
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
            all_ok = false;
        }
    }
    if !all_ok {
        return ctx.make_error(span, shape.vec());
    }
    make_vec_call(ctx, shape, op, hir_args, span)
}
