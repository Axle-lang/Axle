//! Method dispatch on the single concurrency handle type, `Future<T>`.
//!
//! A `Future` is consumed by the `await` keyword, which types in
//! `expr/dispatch/concurrency.rs`; the two methods it keeps are the
//! non-consuming `isAlive()` peek and the bounded `timeout(ms)`, which is
//! written as the operand of an `await` (`await f.timeout(ms)`) and nowhere
//! else. The
//! blocking join belongs to the `Thread` class, an ordinary stdlib class
//! reached through the normal method path — so `.join()` on a future is the
//! wrong-verb confusion **E0719**, not a not-found.

use std::mem;

use axle_common::lang::exception_name;
use axle_diagnostics::Span;
use axle_hir_core::naming::{DEADLINE_FN, IS_ALIVE_METHOD, THREAD_JOIN_METHOD, TIMEOUT_METHOD};
use axle_hir_core::ty::HirType;

use axle_ast::expression::Expression as AstExpression;
use axle_hir::expr::{HirAwaitTimeout, HirCallTarget, HirExpr, HirExprKind};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::signature::check_call_signature;
use crate::hir_builder::stdlib_class;

/// Lower `receiver.method(args)` for a `Future<T>` receiver.
///
/// `isAlive()` is not the re-entry guard's readiness question.
pub(crate) fn concurrency_method_call(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // `timeout` consumes its argument below; `isAlive` takes none, and an
    // erroneous method still lowers what it was handed so nested errors
    // surface.
    if !args.is_empty() && method != TIMEOUT_METHOD {
        ctx.walk_args_for_errors(args);
    }
    match (&receiver.ty, method) {
        (HirType::Future(inner), TIMEOUT_METHOD) => {
            let result_ty = (**inner).clone();
            if ctx.awaited_operand != Some(span) {
                ctx.walk_args_for_errors(args);
                ctx.err(SemanticError::timeout_without_await(span));
                return ctx.make_error(span, result_ty);
            }
            let mut converted: Vec<HirExpr> =
                args.iter().map(|a| convert_expression(ctx, a)).collect();
            if converted.len() != 1 {
                ctx.err(SemanticError::timeout_arity(converted.len(), span));
                return ctx.make_error(span, result_ty);
            }
            let Some(deadline) = deadline_after(ctx, &mut converted, span) else {
                return ctx.make_error(span, result_ty);
            };
            // No signature declares the class this expiry raises; unregistered,
            // the throw would match no `catch` and abort.
            stdlib_class::synthesize(ctx, exception_name::short(exception_name::TIMEOUT), span);
            ctx.make_expr(
                span,
                result_ty,
                HirExprKind::AwaitTimeout(HirAwaitTimeout {
                    future: Box::new(receiver),
                    deadline: Box::new(deadline),
                    unwind: Default::default(),
                }),
            )
        }
        (HirType::Future(_), IS_ALIVE_METHOD) => {
            if !args.is_empty() {
                ctx.err(SemanticError::is_alive_arity(args.len(), span));
            }
            ctx.make_expr(
                span,
                HirType::Bool,
                HirExprKind::HandleIsAlive(Box::new(receiver)),
            )
        }
        // The runtime enforces the same wrong-verb rule.
        (HirType::Future(_), THREAD_JOIN_METHOD) => {
            ctx.err(SemanticError::join_on_future(span));
            ctx.make_error(span, HirType::Unit)
        }
        (HirType::Future(_), other) => {
            ctx.err(SemanticError::future_method_not_found(other, span));
            ctx.make_error(span, HirType::Unit)
        }
        (recv_ty, other) => {
            let found = ctx.pretty_type(recv_ty);
            ctx.err(SemanticError::method_not_found(&found, other, span));
            ctx.make_error(span, HirType::Unit)
        }
    }
}

/// `__deadline(ms)`: the instant a wait that begins here ends at. `millis` holds
/// the one argument of the `timeout`, checked as any argument is.
fn deadline_after(ctx: &mut LowerCtx, millis: &mut Vec<HirExpr>, span: Span) -> Option<HirExpr> {
    let Some(clock) = stdlib_class::bind_internal(ctx, DEADLINE_FN, span) else {
        ctx.err(SemanticError::lowering_invariant_broken(
            TIMEOUT_METHOD,
            "the standard library exports no deadline",
            span,
        ));
        return None;
    };
    check_call_signature(ctx, clock, millis, span);
    let target = HirCallTarget::Function(clock);
    Some(ctx.make_call(span, HirType::I64, target, mem::take(millis), span))
}
