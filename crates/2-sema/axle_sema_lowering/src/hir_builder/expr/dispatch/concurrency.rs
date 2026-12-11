//! Concurrency expressions: `spawn f(...)`, `await future`, and async blocks.
//!
//! Every launch surface speaks one handle — `Future<T>` — so `await` peels it
//! without choosing a backing: the runtime door reads the entry kind.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_ast::expression::{Expression as AstExpression, ExpressionKind as AstKind};
use axle_hir::expr::{HirAwait, HirExpr, HirExprKind, HirSpawn};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::async_call;

/// Whether `id` is the stdlib `Thread` class — the class the compiler lowers
/// `Thread::run` / `Thread::create` for and refuses `await` on (E0719).
///
/// Asked of the class's identity, not of a name in scope: a program's own
/// `Thread` is an ordinary class, and the stdlib's may be reached under an
/// alias. Membership in `stdlib_classes` plus the name names exactly one type.
pub(super) fn is_stdlib_thread(ctx: &LowerCtx, id: TypeId) -> bool {
    ctx.program.stdlib_classes.contains(&id)
        && ctx.program.type_def(id).name() == naming::THREAD_TYPE_NAME
}

/// `await future` — block until the future resolves. The one consumption verb
/// for every handle, whatever backing minted it.
pub(crate) fn await_expr(ctx: &mut LowerCtx, future: &AstExpression, span: Span) -> HirExpr {
    let handle = convert_expression(ctx, future);
    // An operand that failed to lower was reported where it failed; a second
    // refusal here would name `<type error>` as the thing awaited.
    if matches!(handle.kind, HirExprKind::Error) || matches!(handle.ty, HirType::Error) {
        return ctx.make_error(span, HirType::Error);
    }
    let ty = match &handle.ty {
        HirType::Future(inner) => (**inner).clone(),
        // The wrong verb, not a missing handle: a `Thread` is `join()`ed.
        HirType::User(id) if is_stdlib_thread(ctx, *id) => {
            ctx.err(SemanticError::await_on_thread(span));
            HirType::Unit
        }
        _ => {
            let found = ctx.pretty_type(&handle.ty);
            ctx.err(SemanticError::await_non_future(&found, span));
            HirType::Unit
        }
    };
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Await(HirAwait {
            future: Box::new(handle),
            unwind: Default::default(),
        }),
    )
}

/// `await all futures` — sugar for `await Async::all(futures)`; both
/// surfaces funnel through the same
/// [`crate::hir_builder::expr::dispatch::calls::async_call::build_join_create`]
/// helper (one recognition site, one set of checks — E0738/E0729).
pub(crate) fn await_all_expr(ctx: &mut LowerCtx, futures: &AstExpression, span: Span) -> HirExpr {
    let joined = async_call::build_join_create(ctx, futures, span);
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
            unwind: Default::default(),
        }),
    )
}

/// `spawn e` — schedule `e` as a task and return a `Future<T>` for
/// the eventual result. Sibling of [`await_expr`].
///
/// Only call / constructor expressions make sense — `spawn 42`
/// has no call target. Diagnose eagerly here rather than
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
    // E0729 is `hir_checks::async_check`'s, over resolved types. A spawned
    // `async fn` call is driven to completion, so peel its `Future<T>` layer.
    let result_ty = match &inner.ty {
        HirType::Future(t) => (**t).clone(),
        other => other.clone(),
    };
    let ty = HirType::Future(Box::new(result_ty));
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Spawn(HirSpawn::task(Box::new(inner))),
    )
}

/// Walk the lowered call/heap-alloc args of a launch operand and
/// reject any that capture the address of a caller-local (E0509): neither a
/// task nor a `Thread::run` entry is bounded by the caller's frame.
pub(super) fn check_spawn_borrow_capture(ctx: &mut LowerCtx, inner: &HirExpr) {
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
                    .find(|l| l.id == *id)
                    .map(|l| l.name.clone())
                    .unwrap_or_else(|| naming::fallback_local_label(id.0)),
                HirExprKind::Param(id) => naming::fallback_param_label(id.0),
                _ => naming::ADDRESS_EXPRESSION_LABEL.to_string(),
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
    use axle_hir_core::ids::FunctionId;

    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;
    use axle_hir::program::HirTypeDef;

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    /// A well-typed operand peels exactly one `Future<T>` layer.
    #[test]
    fn spawn_wraps_operand_in_future() {
        let mut ctx = LowerCtx::new();
        let f = spawn(&mut ctx, &int(0), sp());
        assert_eq!(f.ty, HirType::Future(Box::new(HirType::I32)));
    }

    fn class_def(name: &str) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        }
    }

    /// The launch and the wrong-verb refusal belong to the stdlib `Thread`
    /// alone: a program's own class of that name is an ordinary class, and no
    /// other stdlib class is a `Thread` for sharing the set.
    #[test]
    fn test_is_stdlib_thread_asks_the_class_identity_not_its_spelling() {
        let mut ctx = LowerCtx::new();
        ctx.program.push_type(class_def("Dummy"));
        let user = ctx.program.push_type(class_def(naming::THREAD_TYPE_NAME));
        let stdlib = ctx.program.push_type(class_def(naming::THREAD_TYPE_NAME));
        ctx.program.add_stdlib_class(stdlib);
        let channel = ctx.program.push_type(class_def("Channel"));
        ctx.program.add_stdlib_class(channel);
        assert!(
            !is_stdlib_thread(&ctx, user),
            "a user `Thread` is a user class"
        );
        assert!(is_stdlib_thread(&ctx, stdlib));
        assert!(!is_stdlib_thread(&ctx, channel));
    }

    /// Regression: `spawn 42` must diagnose.
    #[test]
    fn spawn_non_call_errors() {
        let mut ctx = LowerCtx::new();
        let _ = spawn(&mut ctx, &int(42), sp());
        assert!(!ctx.errors.is_empty());
    }

    /// An operand that failed to lower was reported where it failed; `await`
    /// does not refuse its placeholder a second time.
    #[test]
    fn test_await_of_an_unlowered_operand_reports_only_the_operand() {
        let src =
            "fn main() : i32 {\n    let v : i32 = await nowhereDefined();\n    return v;\n}\n";
        let errs = crate::tests::analyze_code(src).expect_err("an unknown callee is refused");
        assert!(errs.iter().any(|e| e.code == ErrorCode::E0002), "{errs:?}");
        assert!(!errs.iter().any(|e| e.code == ErrorCode::E0728), "{errs:?}");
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
        use axle_hir_core::ids::{HirNodeId, LocalId};

        use axle_hir::expr::{HirCallExpr, HirCallTarget};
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
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![addrof],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        check_spawn_borrow_capture(&mut ctx, &call);
        let codes: Vec<_> = ctx.errors.iter().map(|e| e.code).collect();
        assert!(
            codes.contains(&ErrorCode::E0509),
            "expected E0509 in {:?}",
            codes
        );
    }

    /// `spawn fn(value)` (no AddrOf) must NOT trigger E0509 —
    /// pass-by-value is the canonical safe shape.
    #[test]
    fn spawn_with_value_arg_is_clean() {
        use axle_hir_core::ids::{HirNodeId, LocalId};

        use axle_hir::expr::{HirCallExpr, HirCallTarget};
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
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![local],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        check_spawn_borrow_capture(&mut ctx, &call);
        assert!(
            !ctx.errors.iter().any(|e| e.code == ErrorCode::E0509),
            "value-arg spawn must not trigger E0509: {:?}",
            ctx.errors
        );
    }
}
