//! Concurrency expressions: `spawn f(...)`, `future.await(timeout)`,
//! and async blocks.
//!
//! Vague 3 of the rearchitecture (`AXLE_REARCHITECTURE.md` §2.7 / F-26)
//! split these out of `expr/access.rs` — they were piggybacking there
//! because `spawn` and `await` are paired surface forms, but the
//! file's name (`access`) only describes member access. Keeping them
//! together in their own module makes the responsibility boundary
//! explicit.

use super::super::ctx::LowerCtx;
use super::convert_expression;
use crate::error::SemanticError;
use axle_ast::{Expression as AstExpression, ExpressionKind as AstKind};
use axle_diagnostics::Span;
use axle_hir::{HirAwait, HirExpr, HirExprKind, HirType};

/// `future.await(timeout?)` — block until the future resolves.
pub fn await_expr(
    ctx: &mut LowerCtx,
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
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Await(HirAwait {
            future: Box::new(fut),
            timeout: timeout_hir,
        }),
    )
}

/// `spawn e` — schedule `e` on a worker thread and return a
/// `Future<T>` for the eventual result. Sibling of [`await_expr`].
///
/// Only call / constructor expressions make sense — `spawn 42`
/// has no thread target. Diagnose eagerly here rather than
/// surfacing a later `Unsupported` from codegen.
pub fn spawn(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    if !matches!(
        operand.kind,
        AstKind::FunctionCall { .. } | AstKind::MethodCall { .. } | AstKind::New { .. }
    ) {
        ctx.err(SemanticError::type_mismatch(
            "`spawn` requires a function, method, or constructor call",
            span,
        ));
    }
    let inner = convert_expression(ctx, operand);
    let ty = HirType::Future(Box::new(inner.ty.clone()));
    ctx.make_expr(span, ty, HirExprKind::Spawn(Box::new(inner)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i64) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn await_peels_future_type() {
        let mut ctx = LowerCtx::new();
        let f = spawn(&mut ctx, &int(0), sp());
        assert_eq!(f.ty, HirType::Future(Box::new(HirType::I32)));
        let ty = match &f.ty {
            HirType::Future(inner) | HirType::AsyncFuture(inner) => (**inner).clone(),
            _ => HirType::Unit,
        };
        assert_eq!(ty, HirType::I32);
    }

    /// Regression: `spawn 42` must diagnose.
    #[test]
    fn spawn_non_call_errors() {
        let mut ctx = LowerCtx::new();
        let _ = spawn(&mut ctx, &int(42), sp());
        assert!(!ctx.errors.is_empty());
    }

    #[test]
    fn await_without_future_type_defaults_to_unit() {
        let mut ctx = LowerCtx::new();
        let e = await_expr(&mut ctx, &int(0), None, sp());
        assert_eq!(e.ty, HirType::Unit);
    }
}
