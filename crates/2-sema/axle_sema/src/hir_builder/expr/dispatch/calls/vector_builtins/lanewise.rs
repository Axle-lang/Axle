//! Lane-by-lane integer ops — `laneMin`, `laneMax`, `abs`, `addSaturating`,
//! `subSaturating`, `mulHigh`, `dotPairs`, `leadingZeros`, `popcount`.
//!
//! All are instance forms on integer lanes: the binary ones take one more
//! vector of the receiver's exact shape, the unary ones none. Two narrow the
//! lane kind further — `abs` to signed lanes (an unsigned lane is its own
//! absolute value, so accepting it would only hide a wrong type), and
//! `dotPairs` to the signed lanes that have a lane twice as wide
//! ([`axle_hir::VectorShape::pair_sums`]).

use axle_diagnostics::Span;
use axle_hir::{HirExpr, VectorOp, VectorShape};

use super::helpers::{check_vec_operands, expect_arity, rec_err};
use super::{make_vec_call, LowerCtx, SemanticError};

/// `true` for the ops this module builds.
pub(super) fn is_lanewise(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::LaneMin
            | VectorOp::LaneMax
            | VectorOp::Abs
            | VectorOp::AddSaturating
            | VectorOp::SubSaturating
            | VectorOp::MulHigh
            | VectorOp::DotPairs
            | VectorOp::LeadingZeros
            | VectorOp::PopCount
    )
}

/// `recv.op(extra…)` for a lane-wise `op`.
pub(super) fn build_lanewise(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    op: VectorOp,
    recv: HirExpr,
    extra: Vec<HirExpr>,
    span: Span,
) -> HirExpr {
    let operands = if is_unary(op) { 0 } else { 1 };
    if !expect_arity(ctx, shape, op, &extra, operands, span)
        || !lane_kind_admits(ctx, shape, op, span)
        || !check_vec_operands(ctx, shape, op, &extra, span)
    {
        return rec_err(ctx, shape, op, span);
    }
    let mut args = vec![recv];
    args.extend(extra);
    make_vec_call(ctx, shape, op, args, span)
}

fn is_unary(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::Abs | VectorOp::LeadingZeros | VectorOp::PopCount
    )
}

/// `true` when `shape`'s lane kind is one `op` is defined on; otherwise
/// reports the narrowest rule it breaks.
fn lane_kind_admits(ctx: &mut LowerCtx, shape: VectorShape, op: VectorOp, span: Span) -> bool {
    let name = shape.name();
    if shape.elem.is_float() {
        ctx.err(SemanticError::vector_lane_op_requires_integer(
            &name,
            op.method_name(),
            span,
        ));
        return false;
    }
    match op {
        VectorOp::Abs if !shape.elem.is_signed() => {
            ctx.err(SemanticError::vector_op_requires_signed(
                &name,
                op.method_name(),
                span,
            ));
            false
        }
        VectorOp::DotPairs if shape.pair_sums().is_none() => {
            ctx.err(SemanticError::vector_dot_pairs_lanes(&name, span));
            false
        }
        _ => true,
    }
}
