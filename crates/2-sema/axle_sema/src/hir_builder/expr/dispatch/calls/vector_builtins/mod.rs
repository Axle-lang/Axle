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
//! Ops that act on an existing vector are instance methods, validated
//! inline in [`dispatch_vec_instance`]. The type-name form (`dispatch_method`)
//! is reserved for the producers + `select`, split by family:
//!
//! - [`splat`]  — `Splat`, `LiteralConstruct`
//! - [`memory`] — `Load` (the producer; `store` is the instance form)
//! - [`blend`]  — `Select`
//! - [`lane`]   — the `Extract` / `Insert` SSOT builders (shared by the
//!   index `v[k]` and instance `v.lane(k)` / `v.withLane(k, x)` forms)
//! - [`mask`]   — the `v.movemask()` receiver-shape validator
//! - [`shape`]  — shared type-shape helpers + the `make_vec_call`
//!   factory and `check_*_arg` validators reused across op modules
//!
//! Ops with no sub-module are validated inline in
//! [`dispatch_vec_instance`]: the reductions `Sum` / `Max` / `Min`, the
//! lane-wise comparisons `Eq` / `Lt` / `Gt` (`a.eq(b)`, `a.lt(b)`,
//! `a.gt(b)`, via `check_vec_operands`), and
//! `Movemask` (shape check delegated to [`mask`]).
//!
//! # Diagnostics
//!
//! Per-op factories enforce arity + arg type. Any breach emits one
//! of E0714 / E0715 / E0716 / E0717 / E0718 (defined in
//! `axle_sema::error::code`) and returns a recovery `Error`
//! expression so downstream passes keep walking.

mod blend;
mod helpers;
mod lane;
mod mask;
mod memory;
mod shape;
mod splat;

use helpers::{
    check_vec_operands, expect_arity, extra_into_1, extra_into_2, internal_dispatch_invariant,
    rec_err,
};
pub(crate) use lane::build_lane_extract;
pub(crate) use splat::splat_lane_scalar;

use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirType, VectorElem, VectorOp, VectorShape};

use super::return_ty;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::types;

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

/// `true` for a name the literal-list constructor intercepts ahead of every
/// user function (`f32x8`, `i32x4`, …): a user `fn` under such a name is
/// unreachable, so its declaration is refused where it is written.
pub(crate) fn is_reserved_construct_name(name: &str) -> bool {
    parse_vec_recv(name).is_some()
}

fn parse_vec_recv(name: &str) -> Option<VectorShape> {
    let ty = types::parse_simd_vec_name(name)?;
    VectorShape::from_vec_type(&ty)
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
        // Producers fabricate a vector, so the receiver is genuinely
        // the type name (`f32x8.splat(0.0)`, `f32x8.load(buf, i)`).
        VectorOp::Splat => splat::build_splat(ctx, shape, args, span),
        VectorOp::Load => memory::build_load(ctx, shape, args, span),
        // `select`'s receiver is conceptually the mask (an integer
        // shape), not the value shape, so it keeps the type-name form
        // (`f32x4.select(mask, a, b)`).
        VectorOp::Select => blend::build_select(ctx, shape, args, span),
        // Every op that acts on an existing vector is an instance
        // method: `v.sum()`, `a.fma(b, c)`, `a.eq(b)`, `v.movemask()`,
        // `v.store(buf, i)`, `v.shuffle(idx)`, `v.lane(k)` /
        // `v.withLane(k, x)`. The type-name spelling is rejected so the
        // value receiver stays the single canonical surface.
        VectorOp::Fma
        | VectorOp::Store
        | VectorOp::Sum
        | VectorOp::Max
        | VectorOp::Min
        | VectorOp::Shuffle
        | VectorOp::Eq
        | VectorOp::Lt
        | VectorOp::Gt
        | VectorOp::Movemask
        | VectorOp::Extract
        | VectorOp::Insert => {
            ctx.err(SemanticError::vector_op_needs_instance_receiver(
                &shape.name(),
                method,
                span,
            ));
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, return_ty::vector_builtin_return_type(shape, op))
        }
        // Two ops have no method form at all, so `method_to_op` never
        // yields them and reaching here means that invariant broke:
        // `LiteralConstruct` is the bare `f32x8(…)` ctor built by
        // `try_vector_construct`, and `EqMovemask` is the fused pair built
        // by `hir_passes::peephole` out of an already-lowered `Eq` and
        // `Movemask`. Surface an internal diagnostic rather than aborting.
        VectorOp::LiteralConstruct => {
            ctx.err(SemanticError::vector_op_has_no_method_form(
                "LiteralConstruct",
                "try_vector_construct",
                span,
            ));
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, HirType::Unit)
        }
        VectorOp::EqMovemask => {
            ctx.err(SemanticError::vector_op_has_no_method_form(
                "EqMovemask",
                "hir_passes::peephole",
                span,
            ));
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
        "lt" => VectorOp::Lt,
        "gt" => VectorOp::Gt,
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
    let ty = return_ty::vector_builtin_return_type(shape, op);
    ctx.make_call(
        span,
        ty,
        HirCallTarget::VectorBuiltin { shape, op },
        args,
        span,
    )
}

/// `VectorShape` of a `HirType::Vec`, else `None`. The value-side mirror
/// of `parse_vec_recv` (which keys off a type *name*): used to route a
/// `Vec`-typed receiver (`v[k]`, `v.method(..)`) into the SIMD path.
pub(crate) fn vec_shape(ty: &HirType) -> Option<VectorShape> {
    VectorShape::from_vec_type(ty)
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
        ctx.err(SemanticError::vector_op_needs_type_receiver(
            &shape.name(),
            method,
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    }
    let extra: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();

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
        VectorOp::Sum | VectorOp::Max | VectorOp::Min => {
            if !expect_arity(ctx, shape, op, &extra, 0, span) {
                return rec_err(ctx, shape, op, span);
            }
            vec![recv]
        }
        // `v.movemask()` — receiver only, but the lane kind/count must be
        // admissible (integer lanes, ≤ 32) or codegen's MSB pack trips.
        VectorOp::Movemask => {
            if !expect_arity(ctx, shape, op, &extra, 0, span) {
                return rec_err(ctx, shape, op, span);
            }
            if !mask::check_movemask_shape(ctx, shape, span) {
                return ctx.make_error(span, HirType::I32);
            }
            vec![recv]
        }
        // a.eq(b) / a.lt(b) / a.gt(b) — receiver is operand 0, one more
        // vector operand of the receiver's exact shape
        VectorOp::Eq | VectorOp::Lt | VectorOp::Gt => {
            if !expect_arity(ctx, shape, op, &extra, 1, span) {
                return rec_err(ctx, shape, op, span);
            }
            if !check_vec_operands(ctx, shape, op, &extra, span) {
                return rec_err(ctx, shape, op, span);
            }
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
            if !check_vec_operands(ctx, shape, op, &extra, span) {
                return ctx.make_error(span, shape.vec());
            }
            let mut a = vec![recv];
            a.extend(extra);
            a
        }
        // v.shuffle(indices) — receiver + a materialised i32[lanes] mask
        // vector. `check_shuffle_indices_arg` folds the source array to
        // its constant lane values; we re-wrap those into a
        // `VectorBuiltin { op: LiteralConstruct }` node of the matching
        // integer-mask shape so codegen's `lower_shuffle` receives a
        // genuine `<lanes x i32>` vector (LLVM's `shufflevector` mask
        // operand must itself be a constant) instead of the raw source
        // array, which lowers as an aggregate, never a vector.
        VectorOp::Shuffle => {
            if !expect_arity(ctx, shape, op, &extra, 1, span) {
                return ctx.make_error(span, shape.vec());
            }
            let mask_span = extra[0].span;
            let Some(mask_values) = shape::check_shuffle_indices_arg(ctx, &extra[0], shape, span)
            else {
                return ctx.make_error(span, shape.vec());
            };
            let mask_shape = VectorShape::new(VectorElem::I32, shape.lanes);
            let mask_args: Vec<HirExpr> = mask_values
                .into_iter()
                .map(|v| ctx.make_expr(mask_span, HirType::I32, HirExprKind::IntLiteral(v)))
                .collect();
            let mask = make_vec_call(
                ctx,
                mask_shape,
                VectorOp::LiteralConstruct,
                mask_args,
                mask_span,
            );
            vec![recv, mask]
        }
        // v.store(buf, i) — codegen reads [buf, idx, v]; receiver goes LAST
        VectorOp::Store => {
            if !expect_arity(ctx, shape, op, &extra, 2, span) {
                return ctx.make_error(span, HirType::Unit);
            }
            let buf_ok = shape::check_array_buf_arg(ctx, &extra[0], shape, op, span);
            let idx_ok = shape::check_integer_index_arg(ctx, &extra[1], shape, op, span);
            if !buf_ok || !idx_ok {
                return ctx.make_error(span, HirType::Unit);
            }
            let mut a = extra;
            a.push(recv);
            a
        }
        VectorOp::Extract
        | VectorOp::Insert
        | VectorOp::Select
        | VectorOp::Splat
        | VectorOp::Load
        | VectorOp::LiteralConstruct
        | VectorOp::EqMovemask => {
            // Exhaustiveness anchor (CONV-003): every op here is already
            // handled earlier (lane ops returned in the match above;
            // producers + `Select` rejected by the guard near the top;
            // `EqMovemask` has no surface spelling at all — it is built by
            // `hir_passes::peephole` out of an `Eq` and a `Movemask` this
            // dispatcher already produced), so a new `VectorOp` breaks the
            // build until routed. If routing regresses to here, name the
            // real op in an internal-dispatch diagnostic, not a misleading
            // `method unknown`, and recover.
            internal_dispatch_invariant(ctx, shape, op, span);
            return ctx.make_error(span, HirType::Unit);
        }
    };
    make_vec_call(ctx, shape, op, hir_args, span)
}
