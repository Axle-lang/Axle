//! Read-modify-write on a bounded integer slot.
//!
//! A bounded slot keeps its window because every store goes through
//! `coerce::window_store`. A compound assignment or an increment stores through
//! one arithmetic instruction instead, which nothing checks, so the slot would
//! hold a value its readers assume it cannot.
//!
//! `x op= v` is therefore rewritten as the plain `x = x op v` it abbreviates, so
//! the stored result reaches the same check as any other store. That is only the
//! same program when the target has no effect of its own to evaluate twice, so
//! it is limited to a path to a binding or a field; `++` / `--` yield a value
//! whose meaning (the old one or the new one) the rewrite cannot keep, and a
//! target with an effect cannot be spelled twice. Both are refused with the
//! spelling that works.

use axle_common::NodeId;
use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::expression::BinaryOp as AstBinaryOp;
use axle_ast::expression::{Expression as AstExpression, ExpressionKind};
use axle_hir::expr::{HirExpr, HirLValue};

use super::{assign, lvalue_type};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// The AST id of the rewritten `x op v`: it comes from no parse, and the HIR
/// nodes it lowers to mint their own. Lowering reads no table keyed by an AST id,
/// so the shared id aliases nothing.
const REWRITTEN_NODE_ID: NodeId = NodeId::new(0);

/// The pieces of `target op= value` as written.
pub(super) struct CompoundSite<'a> {
    pub(super) target: &'a AstExpression,
    pub(super) op: &'a AstBinaryOp,
    pub(super) value: &'a AstExpression,
    pub(super) span: Span,
}

/// `Some(lowered)` when the target is a bounded slot — the rewritten store, or
/// the refusal — and `None` when it is any other slot and lowers as written.
pub(super) fn lower_compound(
    ctx: &mut LowerCtx,
    lv: &HirLValue,
    site: &CompoundSite<'_>,
) -> Option<HirExpr> {
    let ty = bounded_slot_type(ctx, lv)?;
    if !site.target.is_place_path() {
        return Some(refuse(ctx, &ty, site.span));
    }
    let combined = AstExpression::new(
        ExpressionKind::Binary {
            left: Box::new(site.target.clone()),
            op: site.op.clone(),
            right: Box::new(site.value.clone()),
        },
        site.span,
        REWRITTEN_NODE_ID,
    );
    Some(assign(ctx, site.target, &combined, site.span))
}

/// `Some(refusal)` when `lv` is a bounded slot, for `++` / `--`.
pub(super) fn refuse_step(ctx: &mut LowerCtx, lv: &HirLValue, span: Span) -> Option<HirExpr> {
    let ty = bounded_slot_type(ctx, lv)?;
    Some(refuse(ctx, &ty, span))
}

/// The declared type of the slot `lv` names, when it declares a window.
fn bounded_slot_type(ctx: &LowerCtx, lv: &HirLValue) -> Option<HirType> {
    let ty = lvalue_type(ctx, lv);
    ty.declared_window().map(|_| ty)
}

fn refuse(ctx: &mut LowerCtx, ty: &HirType, span: Span) -> HirExpr {
    let name = ctx.pretty_type(ty);
    ctx.err(SemanticError::step_of_bounded_slot(&name, span));
    ctx.make_error(span, ty.peel_bounds().clone())
}
