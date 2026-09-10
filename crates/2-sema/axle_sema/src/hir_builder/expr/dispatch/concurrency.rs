//! Concurrency expressions: `spawn f(...)`, `await future`,
//! and async blocks.

use axle_ast::{Expression as AstExpression, ExpressionKind as AstKind};
use axle_diagnostics::Span;
use axle_hir::{AwaitRuntime, HirAwait, HirExpr, HirExprKind, HirType};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;

/// `await future` — block until the future resolves.
pub(crate) fn await_expr(ctx: &mut LowerCtx, future: &AstExpression, span: Span) -> HirExpr {
    let fut = convert_expression(ctx, future);
    // `await` is the async world's verb: it peels `Future<T>` only.
    // A `Task<T>` (thread world) gets the cross-world hint — a
    // thread is joined, not awaited.
    let ty = match &fut.ty {
        HirType::Future(inner) => (**inner).clone(),
        HirType::Task(_) => {
            let found = ctx.pretty_type(&fut.ty);
            ctx.err(SemanticError::await_on_task(&found, span));
            HirType::Unit
        }
        // Any other operand has no future handle to drive; emitting the
        // `Await` over it would resume a coroutine on a non-`Future` value.
        _ => {
            let found = ctx.pretty_type(&fut.ty);
            ctx.err(SemanticError::await_non_future(&found, span));
            HirType::Unit
        }
    };
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Await(HirAwait {
            future: Box::new(fut),
            runtime: AwaitRuntime::Coro,
            unwind: Default::default(),
        }),
    )
}

/// `await all futures` — sugar for `await Async::all(futures)`; both
/// surfaces funnel through the same
/// [`crate::hir_builder::expr::dispatch::calls::async_call::build_join_create`]
/// helper (one recognition site, one set of checks — E0738/E0729).
pub(crate) fn await_all_expr(ctx: &mut LowerCtx, futures: &AstExpression, span: Span) -> HirExpr {
    let joined = crate::hir_builder::expr::dispatch::calls::async_call::build_join_create(
        ctx, futures, span,
    );
    let ty = match &joined.ty {
        HirType::Future(inner) => (**inner).clone(),
        // A bad operand already produced an `Error`-typed placeholder
        // (`build_join_create`'s own diagnostic) — carry it through rather
        // than double-diagnosing a second mismatch here.
        other => other.clone(),
    };
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Await(HirAwait {
            future: Box::new(joined),
            runtime: AwaitRuntime::Coro,
            unwind: Default::default(),
        }),
    )
}

/// `spawn e` — schedule `e` on a worker thread and return a
/// `Task<T>` for the eventual result. Sibling of [`await_expr`].
///
/// Only call / constructor expressions make sense — `spawn 42`
/// has no thread target. Diagnose eagerly here rather than
/// surfacing a later `Unsupported` from codegen.
pub(crate) fn spawn(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    if !matches!(
        operand.kind,
        AstKind::FunctionCall { .. } | AstKind::MethodCall { .. } | AstKind::New { .. }
    ) {
        ctx.err(SemanticError::spawn_requires_call(span));
    }
    let inner = convert_expression(ctx, operand);
    check_spawn_borrow_capture(ctx, &inner);
    // The non-portable-result gate (E0729) lives in `hir_checks::async_check`,
    // which runs after lowering with the resolved program types — so a result
    // type that cannot ride the uniform `i64` task handle is rejected there
    // with the source span, never as a codegen `internal_err`.
    //
    // `spawn` of an `async fn` is allowed (thread-per-core): the worker DRIVES
    // the coroutine to completion on its own loop, so the `Task` yields the
    // future's resolved value, not the `Future` handle. Peel one `Future<T>`
    // layer so `spawn asyncFn() : Task<T>`, matching `spawn syncFn() : Task<T>`.
    let result_ty = match &inner.ty {
        HirType::Future(t) => (**t).clone(),
        other => other.clone(),
    };
    let ty = HirType::Task(Box::new(result_ty));
    ctx.make_expr(span, ty, HirExprKind::Spawn(Box::new(inner)))
}

/// Walk the lowered call/heap-alloc args of a `spawn` operand and
/// reject any that capture the address of a caller-local. The
/// spawned thread is not bounded by the caller's stack frame —
/// the borrow would dangle when the caller returns. E0509.
fn check_spawn_borrow_capture(ctx: &mut LowerCtx, inner: &HirExpr) {
    let args: &[HirExpr] = match &inner.kind {
        HirExprKind::Call(c) => &c.args,
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) | HirExprKind::SharedAlloc(a) => {
            &a.args
        }
        HirExprKind::ArenaAlloc(a) => &a.args,
        _ => return,
    };
    for arg in args {
        flag_borrowed_caller_locals(ctx, arg);
    }
}

/// Recursively flag any `&local` / `&param` reaching a `spawn` argument.
/// Descends through a nested call **only when that call itself returns a
/// borrow** (`g(&x)` typed `Borrow<T>` propagates its borrow into the value
/// handed to `spawn`); a call returning an owned value consumes its args'
/// borrows before the thread starts, so it is safe and not descended into.
fn flag_borrowed_caller_locals(ctx: &mut LowerCtx, arg: &HirExpr) {
    match &arg.kind {
        HirExprKind::AddrOf(addr_inner) => {
            let name = match &addr_inner.kind {
                HirExprKind::Local(id) => ctx
                    .fn_ctx
                    .current_locals
                    .iter()
                    .find(|l| l.id.0 == id.0)
                    .map(|l| l.name.clone())
                    .unwrap_or_else(|| axle_hir::naming::fallback_local_label(id.0)),
                HirExprKind::Param(id) => axle_hir::naming::fallback_param_label(id.0),
                _ => "<address-expression>".to_string(),
            };
            ctx.err(SemanticError::spawn_borrows_caller_local(&name, arg.span));
        }
        HirExprKind::Call(c) if matches!(arg.ty, HirType::Borrow(_)) => {
            for nested in &c.args {
                flag_borrowed_caller_locals(ctx, nested);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn await_peels_future_type() {
        let mut ctx = LowerCtx::new();
        let f = spawn(&mut ctx, &int(0), sp());
        assert_eq!(f.ty, HirType::Task(Box::new(HirType::I32)));
        // The shared `handle_inner` accessor unwraps either world's
        // handle to its result type — the SSOT for the "peel a handle"
        // operation the spawn / await / segmenter paths share.
        assert_eq!(f.ty.handle_inner(), Some(&HirType::I32));
        assert_eq!(HirType::I32.handle_inner(), None);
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
        let e = await_expr(&mut ctx, &int(0), sp());
        assert_eq!(e.ty, HirType::Unit);
    }

    /// E0509: a `spawn` whose lowered Call carries an
    /// `AddrOf(Local)` argument must produce a
    /// `SemanticError::spawn_borrows_caller_local`. Synthesises
    /// the HIR shape directly because AST `AddressOf` lowering
    /// requires a typed binding fixture that's heavier than the
    /// invariant we want to assert.
    #[test]
    fn spawn_with_addrof_local_emits_e0509() {
        use axle_hir::{HirCallExpr, HirCallTarget, HirNodeId, LocalId};
        let mut ctx = LowerCtx::new();
        let local = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        let addrof = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Borrow(Box::new(HirType::I32)),
            HirExprKind::AddrOf(Box::new(local)),
        );
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(axle_hir::FunctionId::new(0)),
                args: vec![addrof],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        check_spawn_borrow_capture(&mut ctx, &call);
        let codes: Vec<_> = ctx.errors.iter().map(|e| e.code).collect();
        assert!(
            codes.contains(&crate::error::ErrorCode::E0509),
            "expected E0509 in {:?}",
            codes
        );
    }

    /// `spawn fn(value)` (no AddrOf) must NOT trigger E0509 —
    /// pass-by-value is the canonical safe shape.
    #[test]
    fn spawn_with_value_arg_is_clean() {
        use axle_hir::{HirCallExpr, HirCallTarget, HirNodeId, LocalId};
        let mut ctx = LowerCtx::new();
        let local = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(axle_hir::FunctionId::new(0)),
                args: vec![local],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        check_spawn_borrow_capture(&mut ctx, &call);
        assert!(
            !ctx.errors
                .iter()
                .any(|e| e.code == crate::error::ErrorCode::E0509),
            "value-arg spawn must not trigger E0509: {:?}",
            ctx.errors
        );
    }
}
