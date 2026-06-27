//! Primitive-receiver method dispatch — `"abc".length()` /
//! `"abc".equals(x)` / … as if `string` were an object.
//!
//! `string` is a primitive type (HirType::String) — it has no
//! method table on `HirTypeDef::Class`. To make `s.method(args)`
//! work without changing the type system, the dispatcher routes
//! the call to an already-existing stdlib free function and
//! passes the receiver as the first argument :
//!
//! ```text
//!     "abc".length()        ⇒  stringLength("abc")
//!     "abc".equals(other)   ⇒  stringEquals("abc", other)
//! ```
//!
//! The stdlib `axle/text/text.axle` already declares those `stringX`
//! free functions; we just need to pull them into scope through the
//! same `stdlib_class::synthesize` path that `string_concat` uses.

use super::signature;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::stdlib_class;
use axle_diagnostics::Span;
use axle_hir::primitive_methods;
use axle_hir::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirType};

/// Try to lower `receiver.method(args)` as a stdlib free-function
/// call when `receiver.ty == HirType::String`. Returns `None` if
/// the method isn't part of the primitive-string surface — caller
/// falls through to the regular `method_not_found` path.
pub(super) fn try_string_method(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    method: &str,
    method_span: Span,
    extra_args: Vec<HirExpr>,
    span: Span,
) -> Option<HirExpr> {
    let (fn_name, ret_ty) = primitive_methods::string_method(method)?;
    lower_to_free_fn(
        ctx,
        receiver,
        fn_name,
        ret_ty,
        extra_args,
        span,
        method_span,
    )
}

/// Try to lower `receiver.method(args)` for numeric / bool receivers
/// (`i32`, `i64`, `f64`, `bool`). Currently covers `toString()`. Same
/// shape as [`try_string_method`] — caller falls through to the
/// regular `method_not_found` diagnostic on miss.
pub(super) fn try_numeric_method(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    method: &str,
    method_span: Span,
    extra_args: Vec<HirExpr>,
    span: Span,
) -> Option<HirExpr> {
    let (fn_name, ret_ty) = primitive_methods::numeric_method(&receiver.ty, method)?;
    lower_to_free_fn(
        ctx,
        receiver,
        fn_name,
        ret_ty,
        extra_args,
        span,
        method_span,
    )
}

fn lower_to_free_fn(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    fn_name: &str,
    ret_ty: HirType,
    extra_args: Vec<HirExpr>,
    span: Span,
    callee_span: Span,
) -> Option<HirExpr> {
    // Pull the stdlib helper into scope (no-op if already there).
    stdlib_class::synthesize(ctx, fn_name, span);
    // If the stdlib metadata didn't ship the helper (bootstrap /
    // test harness without prelude), bail and let the regular
    // method dispatch surface `method_not_found`.
    let fid = ctx.naming.ids.lookup_function(fn_name)?;
    let mut hir_args = Vec::with_capacity(1 + extra_args.len());
    hir_args.push(receiver);
    hir_args.extend(extra_args);
    // Reuse the regular call-site signature pass so each argument is
    // wrapped in an implicit-widening `Cast` against the resolved
    // helper's declared param types. Without it a method like
    // `s.byteAt(0)` would pass an `i32` literal into the native
    // `__stringByteAt(string, i64)` slot — codegen then emits an
    // `i32` argument against an `i64` declaration (invalid IR caught
    // by `module.verify()`).
    signature::check_call_signature(ctx, fid, &mut hir_args, span);
    Some(ctx.make_expr(
        span,
        ret_ty,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(fid),
            args: hir_args,
            callee_span,
            effect: Default::default(),
        }),
    ))
}
