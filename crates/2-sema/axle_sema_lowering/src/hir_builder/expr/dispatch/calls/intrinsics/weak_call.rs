//! The `Weak` half of the ownership verbs: `upgrade w`. The `Shared` half is
//! [`shared_call`](super::shared_call).

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::expression::Expression as AstExpression;
use axle_hir::expr::{HirExpr, HirExprKind};

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;

use super::shared_call::refuse_operand_tier;

/// `upgrade operand` — recover a `Shared<T>` if the payload is still alive, else
/// `null`. The operand is a `Weak<T>` (`HeapWeak`); the result is
/// `Nullable<Shared<T>>`, and the operand stays live.
pub(crate) fn upgrade(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    if !matches!(inner.ty, HirType::Error) && !inner.ty.is_weak_handle() {
        return refuse_operand_tier(ctx, "upgrade", "a `Weak<T>`", &inner.ty, span);
    }
    let shared_ty = match inner.ty.peel_nullable() {
        HirType::HeapWeak(inner_ty) => (**inner_ty).clone(),
        other => other.clone(),
    };
    let result_ty = HirType::Nullable(Box::new(HirType::HeapShared(Box::new(shared_ty))));
    ctx.make_expr(span, result_ty, HirExprKind::UpgradeWeak(Box::new(inner)))
}
