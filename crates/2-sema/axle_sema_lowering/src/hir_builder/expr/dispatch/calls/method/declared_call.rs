//! A method call the compiler writes on the author's behalf.
//!
//! Entry: a receiver already lowered, and the name of a method its class is
//! expected to declare taking nothing else. Exit: the call, built by the same
//! tail every written call goes through — its visibility rung, its signature
//! check and its dispatch are the ones `receiver.method()` would get.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;

use axle_hir::expr::HirExpr;

use super::finish::{finish_method_call, MethodCallSite, ReceiverSource};
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::resolution::resolve_overload;

/// `receiver.method()` on an object of `class`, or `None` when no overload of
/// `method` takes only its receiver.
pub(crate) fn call_with_no_argument(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    class: TypeId,
    method: &str,
    span: Span,
) -> Option<HirExpr> {
    let resolved = resolve_overload(ctx, class, method, class, &[])?;
    Some(finish_method_call(
        ctx,
        MethodCallSite {
            resolved,
            method_name: method,
            receiver: ReceiverSource::Value(receiver),
            receiver_class_id: Some(class),
            user_hir_args: Vec::new(),
            labels: &[],
            span,
            method_span: span,
        },
    ))
}
