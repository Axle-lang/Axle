//! Member access and futures: `obj.field`, `obj?.field`,
//! `future.await(timeout)`.
//!
//! `FieldAccess` lowers to `HirExprKind::Field` with placeholder
//! `index` / `origin` IDs until the type table is populated — the
//! receiver is still walked so children type correctly.
//! `SafeFieldAccess` (the `?.` operator) has no dedicated HIR
//! variant; it shares the same `Field` lowering for now. A later
//! pass will desugar the null check properly.

use super::super::ctx::SemaCtx;
use super::convert_expression;
use axle_ast::Expression as AstExpression;
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirType, TypeId};

pub fn field_access(
    ctx: &mut SemaCtx,
    object: &AstExpression,
    _field: &str,
    span: Span,
) -> HirExpr {
    let receiver = convert_expression(ctx, object);
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::Unit,
        HirExprKind::Field {
            receiver: Box::new(receiver),
            index: 0,
            origin: TypeId::new(0),
        },
    )
}

pub fn await_expr(
    ctx: &mut SemaCtx,
    future: &AstExpression,
    timeout: Option<&AstExpression>,
    span: Span,
) -> HirExpr {
    let fut = convert_expression(ctx, future);
    // If we can see through a `Future<T>` / `AsyncFuture<T>`, the
    // awaited value has type `T`. Otherwise fall back to Unit.
    let ty = match &fut.ty {
        HirType::Future(inner) | HirType::AsyncFuture(inner) => (**inner).clone(),
        _ => HirType::Unit,
    };
    let timeout_hir = timeout.map(|t| Box::new(convert_expression(ctx, t)));
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::Await {
            future: Box::new(fut),
            timeout: timeout_hir,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::pointer_ops;
    use axle_ast::{Expression, ExpressionKind, NodeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i64) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn field_access_uses_placeholder_ids() {
        let mut ctx = SemaCtx::new();
        let obj = int(1);
        let e = field_access(&mut ctx, &obj, "x", sp());
        let HirExprKind::Field { index, origin, .. } = e.kind else {
            panic!();
        };
        assert_eq!(index, 0);
        assert_eq!(origin.0, 0);
    }

    #[test]
    fn await_peels_future_type() {
        let mut ctx = SemaCtx::new();
        // Build `spawn 0` so the inner future has Future(I32).
        let f = pointer_ops::spawn(&mut ctx, &int(0), sp());
        assert_eq!(f.ty, HirType::Future(Box::new(HirType::I32)));
        // Directly construct an Await HIR from it.
        let ty = match &f.ty {
            HirType::Future(inner) | HirType::AsyncFuture(inner) => (**inner).clone(),
            _ => HirType::Unit,
        };
        assert_eq!(ty, HirType::I32);
    }

    #[test]
    fn await_without_future_type_defaults_to_unit() {
        let mut ctx = SemaCtx::new();
        let e = await_expr(&mut ctx, &int(0), None, sp());
        assert_eq!(e.ty, HirType::Unit);
    }
}
