//! Method dispatch on the two concurrency handle types —
//! `Task<T>` (thread world) and `Future<T>` (async world).
//!
//! The execution stack is read in the verb: a Task is **joined**,
//! a Future is **awaited**. This module owns the Task surface and
//! the cross-world diagnostics; the `await` keyword's typing lives
//! in `expr/dispatch/concurrency.rs`.

use axle_ast::Expression as AstExpression;
use axle_common::lang::exception_name;
use axle_diagnostics::Span;
use axle_hir::{AwaitRuntime, HirAwait, HirAwaitTimeout, HirExpr, HirExprKind, HirType};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::stdlib_class;

/// Lower `receiver.method(args)` for a `Task<T>` / `Future<T>`
/// receiver.
///
/// `Task<T>`: `.join()` blocks on the worker and takes its result —
/// lowered to the same [`HirExprKind::Await`] node the runtime join
/// rides, so the one-shot linear analysis (E0510) covers joins for
/// free; `.isAlive()` is a non-consuming liveness peek
/// ([`HirExprKind::TaskIsAlive`]).
///
/// `Future<T>` has no methods — it is consumed by the `await`
/// keyword. `.join()` on one gets the cross-world E0719 hint
/// instead of a generic method-not-found.
pub(super) fn concurrency_method_call(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // `timeout` consumes its argument below; the no-arg methods still
    // lower any (erroneous) args so nested errors surface.
    if !args.is_empty() && method != "timeout" {
        ctx.walk_args_for_errors(args);
    }
    match (&receiver.ty, method) {
        (HirType::Task(inner), "join") => {
            let result_ty = (**inner).clone();
            ctx.make_expr(
                span,
                result_ty,
                HirExprKind::Await(HirAwait {
                    future: Box::new(receiver),
                    runtime: AwaitRuntime::Thread,
                    unwind: Default::default(),
                }),
            )
        }
        (HirType::Task(_), "isAlive") => ctx.make_expr(
            span,
            HirType::Bool,
            HirExprKind::TaskIsAlive(Box::new(receiver)),
        ),
        (HirType::Future(inner), "timeout") => {
            let result_ty = (**inner).clone();
            let mut converted: Vec<HirExpr> =
                args.iter().map(|a| convert_expression(ctx, a)).collect();
            if converted.len() != 1 {
                ctx.err(SemanticError::timeout_arity(converted.len(), span));
                return ctx.make_error(span, result_ty);
            }
            let millis = converted
                .pop()
                .expect("timeout args: len checked == 1 above");
            // No Axle signature declares the class this expiry raises, so
            // nothing else puts it in the program — and `main` registers only
            // what the program holds. Unregistered, the throw matches no
            // `catch` at all and aborts.
            stdlib_class::synthesize(ctx, exception_name::short(exception_name::TIMEOUT), span);
            ctx.make_expr(
                span,
                result_ty,
                HirExprKind::AwaitTimeout(HirAwaitTimeout {
                    future: Box::new(receiver),
                    millis: Box::new(millis),
                    unwind: Default::default(),
                }),
            )
        }
        (HirType::Future(_), "join") => {
            let found = ctx.pretty_type(&receiver.ty);
            ctx.err(SemanticError::join_on_future(&found, span));
            ctx.make_error(span, HirType::Unit)
        }
        (HirType::Task(_), other) => {
            ctx.err(SemanticError::task_method_not_found(other, span));
            ctx.make_error(span, HirType::Unit)
        }
        (recv_ty, other) => {
            let found = ctx.pretty_type(recv_ty);
            ctx.err(SemanticError::method_not_found(&found, other, span));
            ctx.make_error(span, HirType::Unit)
        }
    }
}
