//! Vector memory access at `&buf[i]`: the load, a type form
//! (`Tx<L>.load(buf, i)`), and the two stores, instance forms routed here by
//! `instance` — `v.store(buf, i)` and `v.storeCompressed(buf, i, mask)`, which
//! writes only the lanes a mask selects. `buf` must be `elem[]` / `elem[N]`,
//! `i` an integer scalar.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorOp, VectorShape};

use axle_ast::expression::Expression as AstExpression;
use axle_hir::expr::HirExpr;

use super::arguments::helpers::{expect_arity, internal_dispatch_invariant};
use super::arguments::shape::{check_array_buf_arg, check_integer_index_arg};
use super::{make_vec_call, LowerCtx, SemanticError};
use crate::hir_builder::expr;

pub(super) fn build_load(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let op = VectorOp::Load;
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
        .map(|a| expr::convert_expression(ctx, a))
        .collect();
    let buf_ok = check_array_buf_arg(ctx, &hir_args[0], shape, op, span);
    let idx_ok = check_integer_index_arg(ctx, &hir_args[1], shape, op, span);
    if !buf_ok || !idx_ok {
        return ctx.make_error(span, shape.vec());
    }
    make_vec_call(ctx, shape, op, hir_args, span)
}

/// `v.store(buf, i)` — codegen reads the args as `[buf, idx, v]`, the
/// receiver last.
pub(super) fn build_store(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    recv: HirExpr,
    extra: Vec<HirExpr>,
    span: Span,
) -> HirExpr {
    let op = VectorOp::Store;
    if !expect_arity(ctx, shape, op, &extra, 2, span) {
        return ctx.make_error(span, HirType::Error);
    }
    let [buf, idx] = extra.as_slice() else {
        internal_dispatch_invariant(ctx, shape, op, span);
        return ctx.make_error(span, HirType::Error);
    };
    let buf_ok = check_array_buf_arg(ctx, buf, shape, op, span);
    let idx_ok = check_integer_index_arg(ctx, idx, shape, op, span);
    if !buf_ok || !idx_ok {
        return ctx.make_error(span, HirType::Error);
    }
    let mut args = extra;
    args.push(recv);
    make_vec_call(ctx, shape, op, args, span)
}

/// `v.storeCompressed(buf, i, mask)` — `mask` is the integer-mask shape of
/// `v` (the shape `v.eq(w)` answers), a lane stored where it is non-zero.
/// Codegen reads the args as `[buf, idx, mask, v]`.
pub(super) fn build_store_compressed(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    recv: HirExpr,
    extra: Vec<HirExpr>,
    span: Span,
) -> HirExpr {
    let op = VectorOp::StoreCompressed;
    if !expect_arity(ctx, shape, op, &extra, 3, span) {
        return ctx.make_error(span, HirType::Error);
    }
    let [buf, idx, mask] = extra.as_slice() else {
        internal_dispatch_invariant(ctx, shape, op, span);
        return ctx.make_error(span, HirType::Error);
    };
    let buf_ok = check_array_buf_arg(ctx, buf, shape, op, span);
    let idx_ok = check_integer_index_arg(ctx, idx, shape, op, span);
    let mask_shape = shape.integer_mask();
    let mask_ok = mask_shape.matches_vec(&mask.ty);
    if !mask_ok {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            op.method_name(),
            &mask_shape.name(),
            &ctx.pretty_type(&mask.ty),
            span,
        ));
    }
    if !buf_ok || !idx_ok || !mask_ok {
        return ctx.make_error(span, HirType::Error);
    }
    let mut args = extra;
    args.push(recv);
    make_vec_call(ctx, shape, op, args, span)
}
