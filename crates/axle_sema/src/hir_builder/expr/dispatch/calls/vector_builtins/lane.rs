//! `v[k]` / `v.lane(k)` / `v.withLane(k, x)` — lane extraction & insertion.
//!
//! Three surface spellings converge here:
//!   - index form `v[k]`         → `mem::collections::index_access`
//!   - instance form `v.lane(k)` → `method.rs` Vec branch → `dispatch_vec_instance`
//!   - static form `f64x4.lane(v, k)` → `dispatch_method`
//!
//! [`build_lane_extract`] / [`build_lane_insert`] are the single
//! validation+construction point (one `extractelement` / `insertelement`
//! decision shared across all three). The lane index is a const in
//! `[0, lanes)` — verified via `int_eval::try_eval`; a non-const or
//! out-of-range index emits an `E0716` (index family) and recovers.

use super::{make_vec_call, shape::type_matches_scalar};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::int_eval;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirType, VectorOp, VectorShape};

/// Validate the const lane index `idx` against `shape` (integer type,
/// const-foldable, in `[0, lanes)`). Emits at most one `E0716`.
fn validate_lane_index(ctx: &mut LowerCtx, shape: VectorShape, idx: &HirExpr, span: Span) {
    if !idx.ty.is_integer() {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            VectorOp::Extract.method_name(),
            "i32",
            &ctx.pretty_type(&idx.ty),
            span,
        ));
        return;
    }
    match int_eval::try_eval(idx) {
        None => ctx.err(SemanticError::vector_lane_index_not_const(
            &shape.name(),
            span,
        )),
        Some(k) if k < 0 || k >= shape.lanes as i64 => {
            ctx.err(SemanticError::vector_lane_index_out_of_range(
                &shape.name(),
                k,
                shape.lanes,
                span,
            ));
        }
        Some(_) => {}
    }
}

/// `v[k]` / `v.lane(k)` — extract lane `k` as the lane scalar. `recv`
/// and `idx` are already lowered. Result type comes from
/// `vector_builtin_return_type` (the lane scalar) via `make_vec_call`.
pub(crate) fn build_lane_extract(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    recv: HirExpr,
    idx: HirExpr,
    span: Span,
) -> HirExpr {
    validate_lane_index(ctx, shape, &idx, span);
    make_vec_call(ctx, shape, VectorOp::Extract, vec![recv, idx], span)
}

/// `v.withLane(k, x)` — non-destructive lane insertion. `recv`, `idx`,
/// `val` already lowered. `val` must be the lane scalar.
pub(crate) fn build_lane_insert(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    recv: HirExpr,
    idx: HirExpr,
    val: HirExpr,
    span: Span,
) -> HirExpr {
    validate_lane_index(ctx, shape, &idx, span);
    if !type_matches_scalar(&val.ty, shape.elem) {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            VectorOp::Insert.method_name(),
            shape.elem.name(),
            &ctx.pretty_type(&val.ty),
            span,
        ));
    }
    make_vec_call(ctx, shape, VectorOp::Insert, vec![recv, idx, val], span)
}

/// Static form `f64x4.lane(v, k)` — 2 args (vector, index).
pub(super) fn build_lane(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    if args.len() != 2 {
        ctx.err(SemanticError::vector_method_arity(
            &shape.name(),
            VectorOp::Extract.method_name(),
            2,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, shape.elem.to_hir_type());
    }
    let v = convert_expression(ctx, &args[0]);
    let k = convert_expression(ctx, &args[1]);
    check_recv_is_shape(ctx, shape, &v, VectorOp::Extract, span);
    build_lane_extract(ctx, shape, v, k, span)
}

/// Static form `f64x4.withLane(v, k, x)` — 3 args (vector, index, value).
pub(super) fn build_with_lane(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    if args.len() != 3 {
        ctx.err(SemanticError::vector_method_arity(
            &shape.name(),
            VectorOp::Insert.method_name(),
            3,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, shape.vec());
    }
    let v = convert_expression(ctx, &args[0]);
    let k = convert_expression(ctx, &args[1]);
    let x = convert_expression(ctx, &args[2]);
    check_recv_is_shape(ctx, shape, &v, VectorOp::Insert, span);
    build_lane_insert(ctx, shape, v, k, x, span)
}

/// Shared receiver-shape guard for the static forms (the index/instance
/// forms already key off the receiver's `Vec` type, so `recv` is the
/// right shape by construction there).
fn check_recv_is_shape(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    recv: &HirExpr,
    op: VectorOp,
    span: Span,
) {
    if !shape.matches_vec(&recv.ty) && !matches!(recv.ty, HirType::Error) {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            op.method_name(),
            &shape.name(),
            &ctx.pretty_type(&recv.ty),
            span,
        ));
    }
}
