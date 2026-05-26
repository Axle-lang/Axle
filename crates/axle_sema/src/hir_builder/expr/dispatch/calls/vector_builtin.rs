//! SIMD vector method + literal-list dispatch.
//!
//! Entry points called from `method.rs` (for `f32x8.splat(0.0)` etc.)
//! and `free_function.rs` (for the literal-list constructor
//! `f32x8(1.0, …, 8.0)`).
//!
//! Receivers reach us as `Identifier(name)` AST nodes whose `name`
//! parses as a SIMD vector type via
//! [`crate::hir_builder::types::parse_simd_vec_name`]. We resolve
//! the `(method, args)` pair to a [`HirCallTarget::VectorBuiltin`]
//! and return a typed [`HirExpr`].
//!
//! Validation rules per op are in
//! `.claude/docs/simd/builtins.md`; the per-op factories below
//! enforce arity + arg type. Any breach emits E0714 / E0715 / E0716
//! / E0717 / E0718 and returns a recovery `Error` expression.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirType, VectorElem, VectorOp};

/// Detect `f32x8.method(args)` where the receiver name parses as a
/// vector type. Returns `Some` with the lowered call, or `None`
/// when `recv_name` is not a vector-type name (so the caller can
/// fall through to its existing resolution chain).
pub(crate) fn try_vector_method(
    ctx: &mut LowerCtx,
    recv_name: &str,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    let (elem, lanes) = parse_vec_recv(recv_name)?;
    Some(lower_method(ctx, elem, lanes, method, args, span))
}

/// Detect `f32x8(args…)` literal-list constructor when the callee
/// name parses as a vector type.
pub(crate) fn try_vector_construct(
    ctx: &mut LowerCtx,
    callee_name: &str,
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    let (elem, lanes) = parse_vec_recv(callee_name)?;
    Some(lower_literal_construct(ctx, elem, lanes, args, span))
}

fn parse_vec_recv(name: &str) -> Option<(VectorElem, u32)> {
    let ty = crate::hir_builder::types::parse_simd_vec_name(name)?;
    if let HirType::Vec { elem, lanes } = ty {
        VectorElem::from_hir_type(&elem).map(|e| (e, lanes))
    } else {
        None
    }
}

fn lower_method(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    match method {
        "splat" => build_splat(ctx, elem, lanes, args, span),
        "fma" => build_fma(ctx, elem, lanes, args, span),
        "load" => build_load(ctx, elem, lanes, args, span),
        "store" => build_store(ctx, elem, lanes, args, span),
        "sum" => build_reduce(ctx, elem, lanes, VectorOp::Sum, "sum", args, span),
        "max" => build_reduce(ctx, elem, lanes, VectorOp::Max, "max", args, span),
        "min" => build_reduce(ctx, elem, lanes, VectorOp::Min, "min", args, span),
        "select" => build_select(ctx, elem, lanes, args, span),
        "shuffle" => build_shuffle(ctx, elem, lanes, args, span),
        _ => {
            ctx.err(SemanticError::vector_method_unknown(
                &vec_type_str(elem, lanes),
                method,
                span,
            ));
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, HirType::Unit)
        }
    }
}

/// `f32x8.splat(v)` — 1 scalar arg of element type.
fn build_splat(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = vec_type_str(elem, lanes);
    if args.len() != 1 {
        ctx.err(SemanticError::vector_method_arity(
            &ty_str,
            "splat",
            1,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, vec_hir_ty(elem, lanes));
    }
    let arg = convert_expression(ctx, &args[0]);
    if !type_matches_scalar(&arg.ty, elem) {
        ctx.err(SemanticError::vector_method_arg_type(
            &ty_str,
            "splat",
            elem_name(elem),
            &ctx.pretty_type(&arg.ty),
            span,
        ));
    }
    make_vec_call(ctx, elem, lanes, VectorOp::Splat, vec![arg], span)
}

/// `f32x8.fma(a, b, c)` — 3 vec args of matching shape, float-only.
fn build_fma(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = vec_type_str(elem, lanes);
    if !elem.is_float() {
        ctx.err(SemanticError::vector_op_requires_float(
            &ty_str, "fma", span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, vec_hir_ty(elem, lanes));
    }
    if args.len() != 3 {
        ctx.err(SemanticError::vector_method_arity(
            &ty_str,
            "fma",
            3,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, vec_hir_ty(elem, lanes));
    }
    let hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    for (i, a) in hir_args.iter().enumerate() {
        if !type_matches_vec(&a.ty, elem, lanes) {
            ctx.err(SemanticError::vector_method_arg_type(
                &ty_str,
                "fma",
                &ty_str,
                &ctx.pretty_type(&a.ty),
                span,
            ));
            let _ = i;
        }
    }
    make_vec_call(ctx, elem, lanes, VectorOp::Fma, hir_args, span)
}

/// `f32x8.load(arr, i)` — placeholder for Commit 2. Sema accepts and
/// records the call; codegen surfaces `Unsupported` until the
/// lowering lands.
fn build_load(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = vec_type_str(elem, lanes);
    if args.len() != 2 {
        ctx.err(SemanticError::vector_method_arity(
            &ty_str,
            "load",
            2,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, vec_hir_ty(elem, lanes));
    }
    let hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    make_vec_call(ctx, elem, lanes, VectorOp::Load, hir_args, span)
}

/// `f32x8.store(arr, i, v)` — placeholder for Commit 2.
fn build_store(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = vec_type_str(elem, lanes);
    if args.len() != 3 {
        ctx.err(SemanticError::vector_method_arity(
            &ty_str,
            "store",
            3,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    }
    let hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    make_vec_call(ctx, elem, lanes, VectorOp::Store, hir_args, span)
}

/// `v.sum()` / `.max()` / `.min()` — 0 user args; the receiver
/// (its HIR value) is the single op arg. The receiver isn't
/// available as an AST node here (the static-dispatch path strips
/// it on detection), so callers go through the user-facing form
/// `f32x8.sum(v)` for explicitness. Sema enforces arity = 1 with
/// receiver type matching.
///
/// (Forms like `v.sum()` are handled in Commit 3 once the
/// receiver-by-value path is wired through the method dispatcher;
/// today the static `f32x8.sum(v)` form covers the same need.)
fn build_reduce(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    op: VectorOp,
    op_name: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = vec_type_str(elem, lanes);
    if args.len() != 1 {
        ctx.err(SemanticError::vector_method_arity(
            &ty_str,
            op_name,
            1,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, elem.to_hir_type());
    }
    let arg = convert_expression(ctx, &args[0]);
    if !type_matches_vec(&arg.ty, elem, lanes) {
        ctx.err(SemanticError::vector_method_arg_type(
            &ty_str,
            op_name,
            &ty_str,
            &ctx.pretty_type(&arg.ty),
            span,
        ));
    }
    make_vec_call(ctx, elem, lanes, op, vec![arg], span)
}

/// `f32x8.select(mask, a, b)` — placeholder for Commit 2.
fn build_select(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = vec_type_str(elem, lanes);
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
    let hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    make_vec_call(ctx, elem, lanes, VectorOp::Select, hir_args, span)
}

/// `v.shuffle(indices)` — placeholder for Commit 2.
fn build_shuffle(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = vec_type_str(elem, lanes);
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
    let hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    make_vec_call(ctx, elem, lanes, VectorOp::Shuffle, hir_args, span)
}

/// `f32x8(v0, v1, …, v7)` — literal-list constructor. Exactly
/// `lanes` args, each of the lane scalar type.
fn lower_literal_construct(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let ty_str = vec_type_str(elem, lanes);
    if args.len() as u32 != lanes {
        ctx.err(SemanticError::vector_literal_lane_mismatch(
            &ty_str,
            lanes,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, vec_hir_ty(elem, lanes));
    }
    let hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    for a in &hir_args {
        if !type_matches_scalar(&a.ty, elem) {
            ctx.err(SemanticError::vector_method_arg_type(
                &ty_str,
                "literal",
                elem_name(elem),
                &ctx.pretty_type(&a.ty),
                span,
            ));
        }
    }
    make_vec_call(ctx, elem, lanes, VectorOp::LiteralConstruct, hir_args, span)
}

fn make_vec_call(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    op: VectorOp,
    args: Vec<HirExpr>,
    span: Span,
) -> HirExpr {
    let ty = match op {
        VectorOp::Splat
        | VectorOp::Load
        | VectorOp::Fma
        | VectorOp::Select
        | VectorOp::Shuffle
        | VectorOp::LiteralConstruct => vec_hir_ty(elem, lanes),
        VectorOp::Sum | VectorOp::Max | VectorOp::Min => elem.to_hir_type(),
        VectorOp::Store => HirType::Unit,
    };
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::VectorBuiltin { elem, lanes, op },
            args,
        }),
    )
}

fn type_matches_scalar(ty: &HirType, elem: VectorElem) -> bool {
    VectorElem::from_hir_type(ty) == Some(elem)
}

fn type_matches_vec(ty: &HirType, elem: VectorElem, lanes: u32) -> bool {
    match ty {
        HirType::Vec { elem: e, lanes: l } => {
            *l == lanes && VectorElem::from_hir_type(e) == Some(elem)
        }
        _ => false,
    }
}

fn vec_hir_ty(elem: VectorElem, lanes: u32) -> HirType {
    HirType::Vec {
        elem: Box::new(elem.to_hir_type()),
        lanes,
    }
}

fn vec_type_str(elem: VectorElem, lanes: u32) -> String {
    format!("{}x{}", elem_name(elem), lanes)
}

fn elem_name(e: VectorElem) -> &'static str {
    match e {
        VectorElem::I8 => "i8",
        VectorElem::I16 => "i16",
        VectorElem::I32 => "i32",
        VectorElem::I64 => "i64",
        VectorElem::F32 => "f32",
        VectorElem::F64 => "f64",
    }
}
