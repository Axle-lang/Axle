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
mod lane;
mod mask;
mod memory;
mod reduce;
mod shape;
mod splat;

pub(crate) use lane::build_lane_extract;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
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
        VectorOp::Extract => lane::build_lane(ctx, shape, args, span),
        VectorOp::Insert => lane::build_with_lane(ctx, shape, args, span),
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
        "lane" => VectorOp::Extract,
        "withLane" => VectorOp::Insert,
        _ => return None,
    })
}

/// Build the final `HirExpr::Call(VectorBuiltin)` node with the
/// correct result type per op. The result shape comes from the single
/// source [`super::return_ty::vector_builtin_return_type`] so the
/// stamped call type and codegen emission share one decision (a
/// lane-wise comparison stamps the integer-mask shape, matching the
/// `sext` destination codegen uses).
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
    let ty = super::return_ty::vector_builtin_return_type(shape, op);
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

/// `VectorShape` of a `HirType::Vec`, else `None`. The value-side mirror
/// of `parse_vec_recv` (which keys off a type *name*): used to route a
/// `Vec`-typed receiver (`v[k]`, `v.method(..)`) into the SIMD path.
pub(crate) fn vec_shape(ty: &HirType) -> Option<VectorShape> {
    match ty {
        HirType::Vec { elem, lanes } => {
            VectorElem::from_hir_type(elem).map(|e| VectorShape::new(e, *lanes))
        }
        _ => None,
    }
}

/// Instance-form vector dispatch — `v.sum()`, `v.fma(b,c)`, `v.lane(k)`, …
/// `recv` is the already-lowered `Vec` receiver; `args` are the trailing
/// (still-AST) arguments. Producers (`splat`/`load`/literal) have no
/// instance form — the receiver is a *value*, not a type name — so they
/// emit E0714. The static `f64x4.op(v, …)` form (via `dispatch_method`)
/// stays as a transitional alias.
pub(crate) fn dispatch_vec_instance(
    ctx: &mut LowerCtx,
    recv: HirExpr,
    shape: VectorShape,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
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
    // Producers have no instance form (the receiver is a value, not a
    // type name). `Select` is excluded too: its receiver is the *mask*
    // (integer shape), so an instance `mask.select(a,b)` would blend in
    // the mask's shape, not the value shape — keep the static
    // `f32x4.select(mask,a,b)` form for blends.
    if matches!(
        op,
        VectorOp::Splat | VectorOp::Load | VectorOp::LiteralConstruct | VectorOp::Select
    ) {
        ctx.err(SemanticError::vector_method_unknown(
            &shape.name(),
            method,
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    }
    let extra: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();

    // Lane ops reuse the shared SSOT builders.
    match op {
        VectorOp::Extract => {
            if !expect_arity(ctx, shape, op, &extra, 1, span) {
                return ctx.make_error(span, shape.elem.to_hir_type());
            }
            return lane::build_lane_extract(ctx, shape, recv, extra_into_1(extra), span);
        }
        VectorOp::Insert => {
            if !expect_arity(ctx, shape, op, &extra, 2, span) {
                return ctx.make_error(span, shape.vec());
            }
            let (k, x) = extra_into_2(extra);
            return lane::build_lane_insert(ctx, shape, recv, k, x, span);
        }
        _ => {}
    }

    // Remaining ops: assemble HIR args in the order codegen reads them,
    // then validate operand shapes via shape.rs helpers.
    let hir_args: Vec<HirExpr> = match op {
        // receiver only
        VectorOp::Sum | VectorOp::Max | VectorOp::Min | VectorOp::Movemask => {
            if !expect_arity(ctx, shape, op, &extra, 0, span) {
                return rec_err(ctx, shape, op, span);
            }
            vec![recv]
        }
        // a.eq(b) — receiver is operand 0, one more vector operand
        VectorOp::Eq => {
            if !expect_arity(ctx, shape, op, &extra, 1, span) {
                return rec_err(ctx, shape, op, span);
            }
            check_vec_operands(ctx, shape, op, &extra, span);
            let mut a = vec![recv];
            a.extend(extra);
            a
        }
        // a.fma(b, c) — float only, 3 vector operands total
        VectorOp::Fma => {
            if !shape.elem.is_float() {
                ctx.err(SemanticError::vector_op_requires_float(
                    &shape.name(),
                    op.method_name(),
                    span,
                ));
                return ctx.make_error(span, shape.vec());
            }
            if !expect_arity(ctx, shape, op, &extra, 2, span) {
                return ctx.make_error(span, shape.vec());
            }
            check_vec_operands(ctx, shape, op, &extra, span);
            let mut a = vec![recv];
            a.extend(extra);
            a
        }
        // v.shuffle(indices) — receiver + i32[lanes]
        VectorOp::Shuffle => {
            if !expect_arity(ctx, shape, op, &extra, 1, span) {
                return ctx.make_error(span, shape.vec());
            }
            shape::check_shuffle_indices_arg(ctx, &extra[0], shape, span);
            let mut a = vec![recv];
            a.extend(extra);
            a
        }
        // v.store(buf, i) — codegen reads [buf, idx, v]; receiver goes LAST
        VectorOp::Store => {
            if !expect_arity(ctx, shape, op, &extra, 2, span) {
                return ctx.make_error(span, HirType::Unit);
            }
            shape::check_array_buf_arg(ctx, &extra[0], shape, op, span);
            shape::check_integer_index_arg(ctx, &extra[1], shape, op, span);
            let mut a = extra;
            a.push(recv);
            a
        }
        VectorOp::Extract
        | VectorOp::Insert
        | VectorOp::Select
        | VectorOp::Splat
        | VectorOp::Load
        | VectorOp::LiteralConstruct => {
            // Handled above (lane ops returned early; producers + Select
            // rejected). Surface a recoverable diagnostic rather than
            // panicking (CONV-023).
            unreachable_internal(ctx, span);
            return ctx.make_error(span, HirType::Unit);
        }
    };
    make_vec_call(ctx, shape, op, hir_args, span)
}

/// Arity guard for an instance op's trailing (non-receiver) args.
fn expect_arity(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    op: VectorOp,
    extra: &[HirExpr],
    want: usize,
    span: Span,
) -> bool {
    if extra.len() == want {
        return true;
    }
    ctx.err(SemanticError::vector_method_arity(
        &shape.name(),
        op.method_name(),
        want,
        extra.len(),
        span,
    ));
    false
}

/// Validate that every operand in `extra` shares the receiver's shape.
fn check_vec_operands(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    op: VectorOp,
    extra: &[HirExpr],
    span: Span,
) {
    for a in extra {
        if !shape.matches_vec(&a.ty) {
            ctx.err(SemanticError::vector_method_arg_type(
                &shape.name(),
                op.method_name(),
                &shape.name(),
                &ctx.pretty_type(&a.ty),
                span,
            ));
        }
    }
}

/// Recovery node typed by the op's return shape (used on an arity miss
/// for the receiver-only / `Eq` ops).
fn rec_err(ctx: &mut LowerCtx, shape: VectorShape, op: VectorOp, span: Span) -> HirExpr {
    ctx.make_error(
        span,
        super::return_ty::vector_builtin_return_type(shape, op),
    )
}

fn extra_into_1(mut v: Vec<HirExpr>) -> HirExpr {
    v.remove(0)
}

fn extra_into_2(mut v: Vec<HirExpr>) -> (HirExpr, HirExpr) {
    let b = v.remove(1);
    let a = v.remove(0);
    (a, b)
}

/// Defensive diagnostic for the unreachable producer/lane arms — keeps
/// `dispatch_vec_instance` panic-free (CONV-023).
fn unreachable_internal(ctx: &mut LowerCtx, span: Span) {
    ctx.err(SemanticError::vector_method_unknown(
        "vector",
        "<internal>",
        span,
    ));
}
