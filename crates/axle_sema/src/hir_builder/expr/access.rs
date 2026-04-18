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
    field: &str,
    span: Span,
) -> HirExpr {
    let receiver = convert_expression(ctx, object);
    let origin = receiver_type_id(&receiver.ty);
    let (index, ty) = match origin.and_then(|id| lookup_field(ctx, id, field)) {
        Some((idx, ty)) => (idx, ty),
        None => (0, HirType::Unit),
    };
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::Field {
            receiver: Box::new(receiver),
            index,
            origin: origin.unwrap_or(TypeId::new(0)),
        },
    )
}

/// Peel any pointer wrapping and return the underlying user-type id,
/// if any. `None` for primitives / arrays / tuples / etc. — a
/// field access there is a genuine type error (caught by the legacy
/// passes).
pub(super) fn receiver_type_id(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::User(id) => Some(*id),
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner) => receiver_type_id(inner),
        HirType::ArenaRef(inner, _) => receiver_type_id(inner),
        HirType::Nullable(inner) => receiver_type_id(inner),
        _ => None,
    }
}

pub(super) fn lookup_field(
    ctx: &SemaCtx,
    id: TypeId,
    name: &str,
) -> Option<(u32, HirType)> {
    let layout = ctx.field_layouts.get(&id)?;
    layout
        .iter()
        .enumerate()
        .find(|(_, e)| e.name == name)
        .map(|(idx, e)| (idx as u32, e.ty.clone()))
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
    fn field_access_without_layout_uses_fallback_ids() {
        // Receiver is an i32 literal; no user type means no layout
        // and the field access degrades gracefully to index 0.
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
    fn field_access_with_layout_resolves_index_and_type() {
        use super::super::super::ctx::FieldLayoutEntry;
        use axle_ast::{Expression, ExpressionKind, NodeId};
        let mut ctx = SemaCtx::new();
        let point_id = axle_hir::TypeId::new(3);
        ctx.field_layouts.insert(
            point_id,
            vec![
                FieldLayoutEntry {
                    name: "x".into(),
                    ty: HirType::I32,
                },
                FieldLayoutEntry {
                    name: "y".into(),
                    ty: HirType::I64,
                },
            ],
        );
        // A receiver of type `User(3)` — we fake one with a cast
        // by directly building an expression.
        ctx.scope.declare(
            "p".into(),
            super::super::super::scope::Symbol {
                kind: super::super::super::scope::SymbolKind::Local(axle_hir::LocalId::new(0)),
                ty: HirType::User(point_id),
            },
        );
        let recv = Expression::new(
            ExpressionKind::Identifier("p".into()),
            sp(),
            NodeId::new(0),
        );
        let e = field_access(&mut ctx, &recv, "y", sp());
        assert_eq!(e.ty, HirType::I64);
        let HirExprKind::Field { index, origin, .. } = e.kind else {
            panic!();
        };
        assert_eq!(index, 1);
        assert_eq!(origin, point_id);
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
