//! The value-receiver form — `v.sum()`, `a.fma(b, c)`, `v.store(buf, i)`,
//! `v.lane(k)`, … — every op that acts on an existing vector.
//!
//! One exhaustive `match` routes each `VectorOp`: a family with a module of
//! its own is built there, the small ones below. An op with no value form — a
//! producer, `select`, a conversion — is refused with E0714; an op no method
//! name reaches (`EqMovemask`, `Permute`, the conversions' variants) reaching
//! here is an internal-dispatch invariant. A new `VectorOp` breaks this match
//! until it is routed (CONV-003).

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorOp, VectorShape};

use axle_ast::expression::Expression as AstExpression;
use axle_hir::expr::HirExpr;

use super::arguments::helpers::{
    check_vec_operands, expect_arity, extra_into_1, extra_into_2, internal_dispatch_invariant,
    rec_err, VectorCall,
};
use super::{
    convert, lane, lanewise, make_vec_call, mask, memory, shuffle, LowerCtx, SemanticError,
};
use crate::hir_builder::expr::convert_expression;

/// `recv.method(args)` for a vector receiver of `shape`; `args` are still AST.
pub(crate) fn dispatch_vec_instance(
    ctx: &mut LowerCtx,
    recv: HirExpr,
    shape: VectorShape,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    if convert::Conversion::named(method).is_some() {
        return needs_type_receiver(ctx, shape, method, args, span);
    }

    let Some(op) = VectorOp::from_method_name(method) else {
        ctx.err(SemanticError::vector_method_unknown(
            &shape.name(),
            method,
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Error);
    };

    // A producer names the shape it makes, and `select`'s receiver is its
    // mask, whose shape is not the value's: both keep the type form.
    if matches!(
        op,
        VectorOp::Splat | VectorOp::Load | VectorOp::LiteralConstruct | VectorOp::Select
    ) {
        return needs_type_receiver(ctx, shape, method, args, span);
    }

    let extra: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    route(
        ctx,
        VectorCall {
            shape,
            op,
            recv,
            extra,
            span,
        },
    )
}

fn needs_type_receiver(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    ctx.err(SemanticError::vector_op_needs_type_receiver(
        &shape.name(),
        method,
        span,
    ));
    ctx.walk_args_for_errors(args);
    ctx.make_error(span, HirType::Error)
}

/// The routing table: one arm per `VectorOp`, each building its call from
/// the lowered receiver and trailing arguments.
fn route(ctx: &mut LowerCtx, call: VectorCall) -> HirExpr {
    let VectorCall {
        shape,
        op,
        recv,
        extra,
        span,
    } = call;

    match op {
        VectorOp::Extract => {
            if !expect_arity(ctx, shape, op, &extra, 1, span) {
                return ctx.make_error(span, shape.elem.to_hir_type());
            }
            lane::build_lane_extract(ctx, shape, recv, extra_into_1(extra), span)
        }
        VectorOp::Insert => {
            if !expect_arity(ctx, shape, op, &extra, 2, span) {
                return ctx.make_error(span, shape.vec());
            }

            let (k, x) = extra_into_2(extra);
            lane::build_lane_insert(ctx, shape, recv, k, x, span)
        }
        VectorOp::Sum | VectorOp::Max | VectorOp::Min => build_reduction(
            ctx,
            VectorCall {
                shape,
                op,
                recv,
                extra,
                span,
            },
        ),
        VectorOp::Eq | VectorOp::Lt | VectorOp::Gt => build_compare(
            ctx,
            VectorCall {
                shape,
                op,
                recv,
                extra,
                span,
            },
        ),
        VectorOp::Fma => build_fma(ctx, shape, recv, extra, span),
        VectorOp::Movemask => mask::build_movemask(ctx, shape, recv, extra, span),
        VectorOp::Store => memory::build_store(ctx, shape, recv, extra, span),
        VectorOp::StoreCompressed => memory::build_store_compressed(ctx, shape, recv, extra, span),
        VectorOp::Shuffle => shuffle::build_shuffle(ctx, shape, recv, extra, span),
        VectorOp::LaneMin
        | VectorOp::LaneMax
        | VectorOp::Abs
        | VectorOp::AddSaturating
        | VectorOp::SubSaturating
        | VectorOp::MulHigh
        | VectorOp::DotPairs
        | VectorOp::LeadingZeros
        | VectorOp::PopCount
        | VectorOp::Sqrt
        | VectorOp::Floor
        | VectorOp::Ceil
        | VectorOp::Trunc
        | VectorOp::Round => lanewise::build_lanewise(
            ctx,
            VectorCall {
                shape,
                op,
                recv,
                extra,
                span,
            },
        ),
        // No method name maps to these — the dispatcher's own guards and the
        // peephole that fuses `EqMovemask` are their only makers — and the
        // type-form ops were refused before routing.
        VectorOp::EqMovemask
        | VectorOp::Convert { .. }
        | VectorOp::Saturate { .. }
        | VectorOp::Reinterpret { .. }
        | VectorOp::Permute { .. }
        | VectorOp::Splat
        | VectorOp::Load
        | VectorOp::LiteralConstruct
        | VectorOp::Gather
        | VectorOp::GatherAddresses
        | VectorOp::LoadInterleaved { .. }
        | VectorOp::Select => {
            internal_dispatch_invariant(ctx, shape, op, span);
            ctx.make_error(span, HirType::Error)
        }
    }
}

/// `v.sum()` / `v.max()` / `v.min()` — the receiver alone.
fn build_reduction(ctx: &mut LowerCtx, call: VectorCall) -> HirExpr {
    let VectorCall {
        shape,
        op,
        recv,
        extra,
        span,
    } = call;

    if !expect_arity(ctx, shape, op, &extra, 0, span) {
        return rec_err(ctx, shape, op, span);
    }
    make_vec_call(ctx, shape, op, vec![recv], span)
}

/// `a.eq(b)` / `a.lt(b)` / `a.gt(b)` — one more vector of the receiver's
/// exact shape, signedness included.
fn build_compare(ctx: &mut LowerCtx, call: VectorCall) -> HirExpr {
    let VectorCall {
        shape,
        op,
        recv,
        extra,
        span,
    } = call;

    if !expect_arity(ctx, shape, op, &extra, 1, span)
        || !check_vec_operands(ctx, shape, op, &extra, span)
    {
        return rec_err(ctx, shape, op, span);
    }

    let mut args = vec![recv];
    args.extend(extra);
    make_vec_call(ctx, shape, op, args, span)
}

/// `a.fma(b, c)` — float lanes, two more vectors of the receiver's shape.
fn build_fma(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    recv: HirExpr,
    extra: Vec<HirExpr>,
    span: Span,
) -> HirExpr {
    let op = VectorOp::Fma;

    if !shape.elem.is_float() {
        ctx.err(SemanticError::vector_op_requires_float(
            &shape.name(),
            op.method_name(),
            span,
        ));
        return rec_err(ctx, shape, op, span);
    }

    if !expect_arity(ctx, shape, op, &extra, 2, span)
        || !check_vec_operands(ctx, shape, op, &extra, span)
    {
        return rec_err(ctx, shape, op, span);
    }

    let mut args = vec![recv];
    args.extend(extra);
    make_vec_call(ctx, shape, op, args, span)
}
