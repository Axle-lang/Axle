//! `Thread::run(f, args…)` — launch a named function on a platform thread —
//! and `Thread::create(f, args…)`, which prepares the same thread and leaves
//! it for the handle's `run()` to start.
//!
//! Compiler-intrinsic dispatch, not a native call: the site mints the same
//! [`HirExprKind::Spawn`] node `spawn f(args)` does, with
//! [`SpawnRuntime::OsThread`] or [`SpawnRuntime::OsThreadCreated`] stamped
//! on it. [`HirSpawn::launch`] seeds the result as discarded — `join()` hands
//! nothing back — and `hir_analyses::thread_result_release` decides its release
//! after instantiation. Codegen reads both stamps (CONV-001).
//!
//! The launch lowers through the ordinary free-function call path, so the
//! entry resolves, the values are checked against its signature, and the
//! E0509 / E0729 checks see this node as they see a `spawn`.
//!
//! Entry: the caller has resolved the receiver to the stdlib `Thread` class.
//! Exit: a `Spawn` node typed as that class, or `None` for a method that is no
//! launch.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::SpawnRuntime;

use axle_ast::expression::{Expression as AstExpression, ExpressionKind as AstKind};
use axle_ast::NodeId;
use axle_hir::expr::{HirExpr, HirExprKind, HirSpawn};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::concurrency::check_spawn_borrow_capture;

/// Compiler-intrinsic dispatch for `Thread::run(entry, args…)` and
/// `Thread::create(entry, args…)` on `thread_class`, the stdlib `Thread`.
/// Returns `None` for any other method, letting the caller fall through —
/// `Thread`'s instance surface (`run`, `join`, `isAlive`) is a genuine native
/// reached through the class's method table.
pub(super) fn thread_run_call(
    ctx: &mut LowerCtx,
    thread_class: TypeId,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    let runtime = launch_runtime(method)?;
    let verb = runtime.verb();
    let Some((entry, values)) = args.split_first() else {
        ctx.err(SemanticError::thread_run_requires_entry(&verb, span));
        return Some(ctx.make_error(span, HirType::Error));
    };
    // A **name**, not a value: the thread entry is one word of code, with
    // nowhere for a closure's environment to go.
    if !matches!(
        entry.kind,
        AstKind::Identifier(_) | AstKind::ScopedPath { .. }
    ) {
        ctx.err(SemanticError::thread_run_entry_not_named(&verb, entry.span));
        ctx.walk_args_for_errors(values);
        return Some(ctx.make_error(span, HirType::Error));
    }
    // Materialised as the AST call it is, so arity and coercion have one set
    // of rules.
    let call = AstExpression::new(
        AstKind::FunctionCall {
            callee: Box::new(entry.clone()),
            args: values.to_vec(),
            generic_args: Vec::new(),
        },
        span,
        NodeId::synthetic(),
    );
    let inner = convert_expression(ctx, &call);
    check_spawn_borrow_capture(ctx, &inner);
    let spawn = HirSpawn::launch(Box::new(inner), runtime);
    // The `Thread` handle, never the entry's value: a wanted value is a
    // `Future<T>`, and `join()` yields nothing.
    let thread_ty = HirType::User(thread_class);
    Some(ctx.make_expr(span, thread_ty, HirExprKind::Spawn(spawn)))
}

/// The backing a `Thread` static launches onto, or `None` for a method that is
/// no launch.
fn launch_runtime(method: &str) -> Option<SpawnRuntime> {
    if method == naming::THREAD_RUN_METHOD {
        Some(SpawnRuntime::OsThread)
    } else if method == naming::THREAD_CREATE_METHOD {
        Some(SpawnRuntime::OsThreadCreated)
    } else {
        None
    }
}
