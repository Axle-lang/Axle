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
//! # Layout
//!
//! Split by op family so adding a method lands in one small file:
//!
//! - [`splat`]  — `Splat`, `LiteralConstruct`
//! - [`fma`]    — `Fma` (with E0718 float-only enforcement)
//! - [`reduce`] — `sum` / `max` / `min`
//! - [`memory`] — `Load` / `Store`
//! - [`blend`]  — `Select` / `Shuffle`
//! - [`shape`]  — shared type-shape helpers + the `make_vec_call`
//!   factory and `check_*_arg` validators reused across op modules
//!
//! # Diagnostics
//!
//! Per-op factories enforce arity + arg type. Any breach emits one
//! of E0714 / E0715 / E0716 / E0717 / E0718 (defined in
//! `axle_sema::error::code`) and returns a recovery `Error`
//! expression so downstream passes keep walking.

mod blend;
mod fma;
mod memory;
mod reduce;
mod shape;
mod splat;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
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
    Some(dispatch_method(ctx, elem, lanes, method, args, span))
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
    Some(splat::build_literal_construct(ctx, elem, lanes, args, span))
}

fn parse_vec_recv(name: &str) -> Option<(VectorElem, u32)> {
    let ty = crate::hir_builder::types::parse_simd_vec_name(name)?;
    if let HirType::Vec { elem, lanes } = ty {
        VectorElem::from_hir_type(&elem).map(|e| (e, lanes))
    } else {
        None
    }
}

fn dispatch_method(
    ctx: &mut LowerCtx,
    elem: VectorElem,
    lanes: u32,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    match method {
        "splat" => splat::build_splat(ctx, elem, lanes, args, span),
        "fma" => fma::build_fma(ctx, elem, lanes, args, span),
        "load" => memory::build_load(ctx, elem, lanes, args, span),
        "store" => memory::build_store(ctx, elem, lanes, args, span),
        "sum" => reduce::build_reduce(ctx, elem, lanes, VectorOp::Sum, "sum", args, span),
        "max" => reduce::build_reduce(ctx, elem, lanes, VectorOp::Max, "max", args, span),
        "min" => reduce::build_reduce(ctx, elem, lanes, VectorOp::Min, "min", args, span),
        "select" => blend::build_select(ctx, elem, lanes, args, span),
        "shuffle" => blend::build_shuffle(ctx, elem, lanes, args, span),
        _ => {
            ctx.err(SemanticError::vector_method_unknown(
                &elem.vec_type_name(lanes),
                method,
                span,
            ));
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, HirType::Unit)
        }
    }
}

/// Build the final `HirExpr::Call(VectorBuiltin)` node with the
/// correct result type per op. Centralised here so adding a new
/// `VectorOp` variant has a single arm to extend.
pub(super) fn make_vec_call(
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
        | VectorOp::LiteralConstruct => shape::vec_hir_ty(elem, lanes),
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
