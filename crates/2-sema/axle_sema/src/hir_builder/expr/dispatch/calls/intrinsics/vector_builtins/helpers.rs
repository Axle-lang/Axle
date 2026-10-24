//! Shared guards + recovery constructors for the instance-form vector
//! dispatcher in [`super`].
//!
//! Each helper either validates one facet of an instance call (arity,
//! operand shape) and reports `true`/`false` so the dispatcher gates
//! HIR construction on it, or fabricates a typed recovery `Error` node
//! so a rejected call keeps downstream passes walking. They emit
//! diagnostics only through the `SemanticError::*` factories — no shape
//! decision is taken here, and no IR-shaping fact is derived.

use axle_diagnostics::Span;
use axle_hir::{HirExpr, VectorOp, VectorShape};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::return_ty;

/// A value-receiver vector call whose arguments are already lowered.
pub(super) struct VectorCall {
    pub(super) shape: VectorShape,
    pub(super) op: VectorOp,
    pub(super) recv: HirExpr,
    /// The trailing (non-receiver) arguments.
    pub(super) extra: Vec<HirExpr>,
    pub(super) span: Span,
}

/// Arity guard for an instance op's trailing (non-receiver) args.
pub(super) fn expect_arity(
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
/// Returns `true` when all match; a `false` result gates HIR
/// construction so a shape-mismatched operand never reaches the
/// element-wise codegen for `eq` / `fma`.
pub(super) fn check_vec_operands(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    op: VectorOp,
    extra: &[HirExpr],
    span: Span,
) -> bool {
    let mut all_ok = true;
    for a in extra {
        if !shape.matches_vec(&a.ty) {
            ctx.err(SemanticError::vector_method_arg_type(
                &shape.name(),
                op.method_name(),
                &shape.name(),
                &ctx.pretty_type(&a.ty),
                span,
            ));
            all_ok = false;
        }
    }
    all_ok
}

/// Recovery node typed by the op's return shape (used on an arity miss
/// for the receiver-only / `Eq` ops).
pub(super) fn rec_err(ctx: &mut LowerCtx, shape: VectorShape, op: VectorOp, span: Span) -> HirExpr {
    ctx.make_error(span, return_ty::vector_builtin_return_type(shape, op))
}

/// Move the single trailing arg out of `v`.
///
/// PRECONDITION: `v.len() == 1` (the `Extract` caller's `expect_arity(…,
/// 1, …)`). `remove(0)` panics on an empty `v`, so the guard must stay
/// upstream of this call.
pub(super) fn extra_into_1(mut v: Vec<HirExpr>) -> HirExpr {
    v.remove(0)
}

/// Move the two trailing args `(a, b)` out of `v` in source order.
///
/// PRECONDITION: `v.len() == 2` (the `Insert` caller's `expect_arity(…,
/// 2, …)`). `remove(1)` precedes `remove(0)` so removing index 0 doesn't
/// shift the old index 1 down; both panic without the upstream guard.
pub(super) fn extra_into_2(mut v: Vec<HirExpr>) -> (HirExpr, HirExpr) {
    let b = v.remove(1);
    let a = v.remove(0);
    (a, b)
}

/// Defensive diagnostic for the structurally-unreachable exhaustiveness
/// arm of `dispatch_vec_instance`. The op's real shape + method name
/// (never a fabricated `"vector"` / `"<internal>"`) keep the message
/// honest if a routing regression surfaces it; recovery is panic-free
/// (CONV-023).
pub(super) fn internal_dispatch_invariant(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    op: VectorOp,
    span: Span,
) {
    ctx.err(SemanticError::vector_method_unknown(
        &shape.name(),
        op.method_name(),
        span,
    ));
}
