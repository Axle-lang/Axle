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
//! Ops that act on an existing vector are instance methods, routed by the
//! one exhaustive table of [`instance`]. The type-name form
//! ([`type_receiver`]) is reserved for the ops that name the shape they
//! produce — the producers, `select` and the conversions. The builders, by
//! family:
//!
//! - [`splat`]  — `Splat`, `LiteralConstruct`
//! - [`memory`] — `Load`, `Store`, `StoreCompressed`
//! - [`blend`]  — `Select`
//! - [`lane`]   — the `Extract` / `Insert` SSOT builders (shared by the
//!   index `v[k]` and instance `v.lane(k)` / `v.withLane(k, x)` forms)
//! - [`mask`]   — `Movemask`
//! - [`convert`] — `Convert` / `Saturate` / `Reinterpret`, whose receiver is
//!   the destination shape
//! - [`lanewise`] — the lane-by-lane integer ops (`laneMin`, `mulHigh`,
//!   `dotPairs`, `leadingZeros`, …)
//! - [`shuffle`] — `Shuffle` and its general form `Permute`
//! - [`instance`] — the reductions, the comparisons and `Fma`, small enough
//!   to live beside the table that routes them
//! - [`shape`]  — shared type-shape helpers and the `check_*_arg`
//!   validators reused across op modules
//!
//! # Diagnostics
//!
//! Per-op factories enforce arity + arg type. Any breach emits one
//! of E0714 / E0715 / E0716 / E0717 / E0718 (defined in
//! `axle_sema::error::code`) and returns a recovery `Error`
//! expression so downstream passes keep walking.

mod blend;
mod convert;
mod helpers;
mod instance;
mod lane;
mod lanewise;
mod mask;
mod memory;
mod shape;
mod shuffle;
mod splat;
mod type_receiver;

pub(crate) use instance::dispatch_vec_instance;
pub(crate) use lane::build_lane_extract;
pub(crate) use splat::splat_lane_scalar;

use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirCallTarget, HirExpr, HirType, VectorOp, VectorShape};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::return_ty;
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
    Some(type_receiver::dispatch_method(
        ctx, shape, method, args, span,
    ))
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

/// Reverse of `VectorOp::method_name()` — turn the spelled-out
/// method into a typed `VectorOp`. Single source of truth so
/// adding a new method = one match arm in both directions.
pub(super) fn method_to_op(method: &str) -> Option<VectorOp> {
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
        "laneMin" => VectorOp::LaneMin,
        "laneMax" => VectorOp::LaneMax,
        "abs" => VectorOp::Abs,
        "addSaturating" => VectorOp::AddSaturating,
        "subSaturating" => VectorOp::SubSaturating,
        "mulHigh" => VectorOp::MulHigh,
        "dotPairs" => VectorOp::DotPairs,
        "leadingZeros" => VectorOp::LeadingZeros,
        "popcount" => VectorOp::PopCount,
        "storeCompressed" => VectorOp::StoreCompressed,
        _ => return None,
    })
}

/// Build the final `HirExpr::Call(VectorBuiltin)` node with the
/// correct result type per op. The result shape comes from the single
/// source [`return_ty::vector_builtin_return_type`] so the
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
