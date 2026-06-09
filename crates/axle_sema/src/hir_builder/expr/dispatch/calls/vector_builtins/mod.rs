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
mod cmp;
mod fma;
mod mask;
mod memory;
mod reduce;
mod shape;
mod splat;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{
    HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirType, VectorElem, VectorOp, VectorShape,
};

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
    let shape = parse_vec_recv(recv_name)?;
    Some(dispatch_method(ctx, shape, method, args, span))
}

/// Detect `f32x8(args…)` literal-list constructor when the callee
/// name parses as a vector type.
pub(crate) fn try_vector_construct(
    ctx: &mut LowerCtx,
    callee_name: &str,
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    let shape = parse_vec_recv(callee_name)?;
    Some(splat::build_literal_construct(ctx, shape, args, span))
}

fn parse_vec_recv(name: &str) -> Option<VectorShape> {
    let ty = crate::hir_builder::types::parse_simd_vec_name(name)?;
    match ty {
        HirType::Vec { elem, lanes } => {
            VectorElem::from_hir_type(&elem).map(|e| VectorShape::new(e, lanes))
        }
        _ => None,
    }
}

fn dispatch_method(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // Resolve `method` → `VectorOp` via the centralised mapping.
    let op = match method_to_op(method) {
        Some(op) => op,
        None => {
            ctx.err(SemanticError::vector_method_unknown(
                &shape.name(),
                method,
                span,
            ));
            ctx.walk_args_for_errors(args);
            return ctx.make_error(span, HirType::Unit);
        }
    };
    match op {
        VectorOp::Splat => splat::build_splat(ctx, shape, args, span),
        VectorOp::Fma => fma::build_fma(ctx, shape, args, span),
        VectorOp::Load => memory::build_load(ctx, shape, args, span),
        VectorOp::Store => memory::build_store(ctx, shape, args, span),
        VectorOp::Sum | VectorOp::Max | VectorOp::Min => {
            reduce::build_reduce(ctx, shape, op, args, span)
        }
        VectorOp::Select => blend::build_select(ctx, shape, args, span),
        VectorOp::Shuffle => blend::build_shuffle(ctx, shape, args, span),
        VectorOp::Eq => cmp::build_eq(ctx, shape, args, span),
        VectorOp::Movemask => mask::build_movemask(ctx, shape, args, span),
        // `LiteralConstruct` doesn't have a method form — it's the
        // bare `f32x8(…)` ctor handled by `try_vector_construct`. The
        // `method_to_op` lookup never yields it, so reaching here means
        // that invariant broke: surface it as an internal diagnostic
        // rather than aborting the process.
        VectorOp::LiteralConstruct => {
            ctx.err(SemanticError::vector_literal_construct_as_method(span));
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, HirType::Unit)
        }
    }
}

/// Reverse of `VectorOp::method_name()` — turn the spelled-out
/// method into a typed `VectorOp`. Single source of truth so
/// adding a new method = one match arm in both directions.
fn method_to_op(method: &str) -> Option<VectorOp> {
    Some(match method {
        "splat" => VectorOp::Splat,
        "fma" => VectorOp::Fma,
        "load" => VectorOp::Load,
        "store" => VectorOp::Store,
        "sum" => VectorOp::Sum,
        "max" => VectorOp::Max,
        "min" => VectorOp::Min,
        "select" => VectorOp::Select,
        "shuffle" => VectorOp::Shuffle,
        "eq" => VectorOp::Eq,
        "movemask" => VectorOp::Movemask,
        _ => return None,
    })
}

/// Build the final `HirExpr::Call(VectorBuiltin)` node with the
/// correct result type per op. Centralised here so adding a new
/// `VectorOp` variant has a single arm to extend.
///
/// Also flips `HirProgram::uses_simd` — codegen's
/// `main_prologue::emit_simd_init` consults that flag to skip
/// `__axle_simd_init` on binaries that never touch SIMD.
pub(super) fn make_vec_call(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    op: VectorOp,
    args: Vec<HirExpr>,
    span: Span,
) -> HirExpr {
    ctx.program.uses_simd = true;
    let ty = match op {
        VectorOp::Splat
        | VectorOp::Load
        | VectorOp::Fma
        | VectorOp::Select
        | VectorOp::Shuffle
        | VectorOp::LiteralConstruct
        | VectorOp::Eq => shape.vec(),
        VectorOp::Sum | VectorOp::Max | VectorOp::Min => shape.elem.to_hir_type(),
        VectorOp::Store => HirType::Unit,
        VectorOp::Movemask => HirType::I32,
    };
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::VectorBuiltin { shape, op },
            args,
            callee_span: span,
            effect: Default::default(),
        }),
    )
}
