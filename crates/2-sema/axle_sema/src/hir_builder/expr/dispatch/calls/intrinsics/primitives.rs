//! Primitive-receiver member dispatch — `"abc".equals(x)` /
//! `"abc".isEmpty()` / the `"abc".length` property / … as if `string`
//! were an object.
//!
//! `string` is a primitive type (HirType::String) — it has no
//! method table on `HirTypeDef::Class`. To make `s.member` work
//! without changing the type system, the dispatcher routes it to an
//! already-existing stdlib free function and passes the receiver as
//! the first argument:
//!
//! ```text
//!     "abc".equals(other)   ⇒  stringEquals("abc", other)   // method
//!     "abc".length          ⇒  stringLength("abc")          // property
//! ```
//!
//! Methods come in through [`try_string_method`]; the `.length`
//! property comes in through [`lower_property_call`] (the member-access
//! lowering resolves it against the `builtin_properties` table). Both
//! share [`lower_to_free_fn`]. The stdlib `axle/text/text.axle` already
//! declares those `stringX` free functions; we just pull them into
//! scope through the same `stdlib_class::synthesize` path that
//! `string_concat` uses.

use axle_diagnostics::Span;
use axle_hir::{primitive_methods, HirCallTarget, HirExpr, HirType};

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::signature;
use crate::hir_builder::stdlib_class;

/// Try to lower `receiver.method(args)` as a stdlib free-function
/// call when `receiver.ty == HirType::String`. Returns `None` if
/// the method isn't part of the primitive-string surface — caller
/// falls through to the regular `method_not_found` path.
pub(crate) fn try_string_method(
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
/// (`i32`, `i64`, `f64`, `bool`) — the magnitude, ordering, rounding,
/// transcendental, classification and rendering surface. Same
/// shape as [`try_string_method`] — caller falls through to the
/// regular `method_not_found` diagnostic on miss.
pub(crate) fn try_numeric_method(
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

/// Lower a built-in property that resolves to a stdlib free-function call on
/// the receiver alone (no extra args) — `string.length` →
/// `__stringLength(receiver)`. The property counterpart of
/// [`try_string_method`], shared with the member-access lowering
/// (`hir_builder::expr::access_grp::access`). `None` when the stdlib helper
/// isn't in scope (bootstrap / prelude-less harness), letting the caller
/// surface the field-lookup error.
pub(crate) fn lower_property_call(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    fn_name: &'static str,
    ret_ty: HirType,
    span: Span,
) -> Option<HirExpr> {
    lower_to_free_fn(ctx, receiver, fn_name, ret_ty, Vec::new(), span, span)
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
    // `s.byteAt(0)` would pass an `i32` literal into the
    // `__stringByteAt(string, i64)` slot — codegen then emits an
    // `i32` argument against an `i64` declaration (invalid IR caught
    // by `module.verify()`).
    signature::check_call_signature(ctx, fid, &mut hir_args, span);
    Some(ctx.make_call(
        span,
        ret_ty,
        HirCallTarget::Function(fid),
        hir_args,
        callee_span,
    ))
}
