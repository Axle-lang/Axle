//! Lane-by-lane ops — `laneMin`, `laneMax`, `abs` on any lanes; `sqrt`,
//! `floor`, `ceil`, `trunc`, `round` on float lanes; `addSaturating`,
//! `subSaturating`, `mulHigh`, `dotPairs`, `leadingZeros`, `popcount` on
//! integer lanes.
//!
//! All are instance forms: the binary ones take one more vector of the
//! receiver's exact shape, the unary ones none. Each follows the scalar
//! method of the same name lane by lane (`f64.min`, `f64.abs`, …), so a vector
//! and a loop over its lanes answer the same bits. Two narrow the lane kind
//! further — integer `abs` to signed lanes (an unsigned lane is its own
//! absolute value, so accepting it would only hide a wrong type), and
//! `dotPairs` to the signed lanes that have a lane twice as wide
//! ([`axle_hir_core::vector::VectorShape::pair_sums`]).

use axle_diagnostics::Span;
use axle_hir_core::vector::{VectorOp, VectorShape};

use axle_hir::expr::HirExpr;

use super::arguments::helpers::{
    check_vec_operands, expect_arity, internal_dispatch_invariant, rec_err, VectorCall,
};
use super::{make_vec_call, LowerCtx, SemanticError};

/// `recv.op(extra…)` for a lane-wise `op`.
pub(super) fn build_lanewise(ctx: &mut LowerCtx, call: VectorCall) -> HirExpr {
    let VectorCall {
        shape,
        op,
        recv,
        extra,
        span,
    } = call;

    // The receiver is one of the op's operands; the rest are arguments.
    let operands = op.lanewise_operands().map_or(0, |n| n - 1);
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

/// `true` when `shape`'s lane kind is one `op` is defined on; otherwise
/// reports the narrowest rule it breaks.
///
/// Three families by lane kind:
///
/// | Ops | Lanes |
/// |---|---|
/// | `laneMin`, `laneMax`, `abs` | any; `abs` on integers wants signed lanes |
/// | `sqrt`, `floor`, `ceil`, `trunc`, `round` | float only |
/// | the saturating, widening and bit-counting ops | integer only |
fn lane_kind_admits(ctx: &mut LowerCtx, shape: VectorShape, op: VectorOp, span: Span) -> bool {
    let name = shape.name();
    let float = shape.elem.is_float();

    match op {
        VectorOp::LaneMin | VectorOp::LaneMax => true,
        VectorOp::Abs if !float && !shape.elem.is_signed() => {
            ctx.err(SemanticError::vector_op_requires_signed(
                &name,
                op.method_name(),
                span,
            ));
            false
        }
        VectorOp::Abs => true,
        VectorOp::Sqrt | VectorOp::Floor | VectorOp::Ceil | VectorOp::Trunc | VectorOp::Round
            if !float =>
        {
            ctx.err(SemanticError::vector_op_requires_float(
                &name,
                op.method_name(),
                span,
            ));
            false
        }
        VectorOp::Sqrt | VectorOp::Floor | VectorOp::Ceil | VectorOp::Trunc | VectorOp::Round => {
            true
        }
        VectorOp::AddSaturating
        | VectorOp::SubSaturating
        | VectorOp::MulHigh
        | VectorOp::DotPairs
        | VectorOp::LeadingZeros
        | VectorOp::PopCount
            if float =>
        {
            ctx.err(SemanticError::vector_lane_op_requires_integer(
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
        VectorOp::DotPairs
        | VectorOp::AddSaturating
        | VectorOp::SubSaturating
        | VectorOp::MulHigh
        | VectorOp::LeadingZeros
        | VectorOp::PopCount => true,
        // Routed elsewhere by `instance`: reaching here is a routing fault,
        // refused rather than admitted without its lane rule.
        VectorOp::Splat
        | VectorOp::Load
        | VectorOp::Store
        | VectorOp::Fma
        | VectorOp::Sum
        | VectorOp::Max
        | VectorOp::Min
        | VectorOp::Select
        | VectorOp::Shuffle
        | VectorOp::LiteralConstruct
        | VectorOp::Eq
        | VectorOp::Movemask
        | VectorOp::EqMovemask
        | VectorOp::Extract
        | VectorOp::Insert
        | VectorOp::Lt
        | VectorOp::Gt
        | VectorOp::Convert { .. }
        | VectorOp::Saturate { .. }
        | VectorOp::Reinterpret { .. }
        | VectorOp::Permute { .. }
        | VectorOp::StoreCompressed
        | VectorOp::Gather
        | VectorOp::GatherAddresses
        | VectorOp::LoadInterleaved { .. } => {
            internal_dispatch_invariant(ctx, shape, op, span);
            false
        }
    }
}
