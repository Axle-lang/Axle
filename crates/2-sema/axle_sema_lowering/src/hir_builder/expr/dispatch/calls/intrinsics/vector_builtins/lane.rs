//! `v[k]` / `v.lane(k)` / `v.withLane(k, x)` — lane extraction & insertion.
//!
//! Two surface spellings converge here:
//!   - index form `v[k]`         → `mem::collections::index_access`
//!   - instance form `v.lane(k)` → `method.rs` Vec branch → `dispatch_vec_instance`
//!
//! [`build_lane_extract`] / [`build_lane_insert`] are the single
//! validation+construction point (one `extractelement` / `insertelement`
//! decision shared by both). The lane index is a const in `[0, lanes)`
//! — verified via `int_eval::try_eval`; a non-const or out-of-range
//! index emits an `E0716` (index family) and recovers.

use axle_diagnostics::Span;
use axle_hir_core::vector::{VectorOp, VectorShape};

use axle_hir::expr::HirExpr;

use super::{
    make_vec_call,
    shape::{adopt_lane_literal, type_matches_scalar},
};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::int_eval;

/// Validate the const lane index `idx` against `shape` (integer type,
/// const-foldable, in `[0, lanes)`). `op` is the actual calling op
/// (`Extract` for `v.lane(k)`, `Insert` for `v.withLane(k, x)`) so the
/// diagnostic names the correct method. Emits at most one `E0716`.
///
/// Returns `true` only when the index is admissible. A `false` result
/// gates HIR construction: an out-of-range or non-const lane index must
/// never reach the `extractelement` / `insertelement` codegen, where it
/// is poison / UB and sema is the sole guard.
fn validate_lane_index(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    op: VectorOp,
    idx: &HirExpr,
    span: Span,
) -> bool {
    if !idx.ty.is_integer() {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            op.method_name(),
            LANE_INDEX_EXPECTED_TY,
            &ctx.pretty_type(&idx.ty),
            span,
        ));
        return false;
    }
    match int_eval::try_eval(idx) {
        None => {
            ctx.err(SemanticError::vector_lane_index_not_const(
                &shape.name(),
                span,
            ));
            false
        }
        Some(k) if k < 0 || k >= shape.lanes as i128 => {
            ctx.err(SemanticError::vector_lane_index_out_of_range(
                &shape.name(),
                k,
                shape.lanes,
                span,
            ));
            false
        }
        Some(_) => true,
    }
}

/// Display name of the expected integer type for a lane index argument.
/// Any integer width is accepted by `idx.ty.is_integer()`; this name
/// is shown only in the "got non-integer" diagnostic branch.
const LANE_INDEX_EXPECTED_TY: &str = "integer";

/// `v[k]` / `v.lane(k)` — extract lane `k` as the lane scalar. `recv`
/// and `idx` are already lowered. Result type comes from
/// `VectorOp::result_type` (the lane scalar) via `make_vec_call`.
pub(crate) fn build_lane_extract(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    recv: HirExpr,
    idx: HirExpr,
    span: Span,
) -> HirExpr {
    if !validate_lane_index(ctx, shape, VectorOp::Extract, &idx, span) {
        return ctx.make_error(span, shape.elem.to_hir_type());
    }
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
    let mut val = val;
    adopt_lane_literal(&mut val, shape.elem);
    let idx_ok = validate_lane_index(ctx, shape, VectorOp::Insert, &idx, span);
    let val_ok = type_matches_scalar(&val.ty, shape.elem);
    if !val_ok {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            VectorOp::Insert.method_name(),
            shape.elem.name(),
            &ctx.pretty_type(&val.ty),
            span,
        ));
    }
    if !idx_ok || !val_ok {
        return ctx.make_error(span, shape.vec());
    }
    make_vec_call(ctx, shape, VectorOp::Insert, vec![recv, idx, val], span)
}
