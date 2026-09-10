//! `object?.method(args)` — null-guarded method call (the safe-call
//! sibling of `object.method(args)`).
//!
//! Desugars through [`super::safe_nav::guard_null`] to a block that binds the
//! receiver to a temp (so it is evaluated exactly once) and a ternary that
//! yields `null` when the temp is `null`, otherwise the resolved call:
//!
//! ```text
//! { let recv = object;
//!   (recv == null) ? null : recv.method(args) }
//! ```
//!
//! No new HIR variant / codegen: it reuses the shared safe-navigation null
//! guard and the ordinary method dispatch (which peels the nullable receiver
//! for resolution). The result type is the method's return type made nullable
//! (`R | null`), pointer-shaped and value-primitive `R` alike.

use axle_ast::{Expression as AstExpression, ExpressionKind as AstKind, NodeId};
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirType};

use super::method;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::safe_nav;

pub(crate) fn safe_method_call(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    method: &str,
    method_span: Span,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let recv = convert_expression(ctx, object);
    if matches!(recv.ty, HirType::Error) {
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    }
    let object_span = object.span;
    safe_nav::guard_null(ctx, recv, span, |ctx, binding| {
        // Resolve the call against the temp; `method_call` peels the nullable
        // receiver. The synthetic identifier resolves by name in scope.
        let recv_ast = AstExpression::new(
            AstKind::Identifier(binding.name.clone()),
            object_span,
            NodeId::new(0),
        );
        method::method_call(ctx, &recv_ast, method, method_span, args, span)
    })
}
