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
//! share [`FreeFnCall::lower`]. The stdlib `axle/text/text.axle` already
//! declares those `stringX` free functions; we just pull them into
//! scope through the same [`stdlib_class::synthesize`] path that
//! `string_concat` uses.

use axle_diagnostics::Span;
use axle_hir_core::tables::integer_intents::integer_intent;
use axle_hir_core::tables::primitive_methods;
use axle_hir_core::tables::vector_math::VectorMath;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::IntExtremum;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};

use super::integer_intents;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::signature;
use crate::hir_builder::stdlib_class;

/// Try to lower `receiver.method(args)` as a stdlib free-function
/// call when `receiver.ty == HirType::String`. Returns `None` if
/// the method isn't part of the primitive-string surface — caller
/// falls through to the regular `method_not_found` path.
pub(crate) fn try_string_method(
    ctx: &mut LowerCtx,
    call: PrimitiveMethodCall<'_>,
) -> Option<HirExpr> {
    let (fn_name, ret_ty) = primitive_methods::string_method(call.method)?;
    call.into_free_fn(fn_name, ret_ty).lower(ctx)
}

/// Try to lower `receiver.method(args)` for numeric / bool receivers
/// (`i32`, `i64`, `f64`, `bool`) — the magnitude, ordering, rounding,
/// transcendental, classification and rendering surface. Same
/// shape as [`try_string_method`] — caller falls through to the
/// regular `method_not_found` diagnostic on miss.
pub(crate) fn try_numeric_method(
    ctx: &mut LowerCtx,
    call: PrimitiveMethodCall<'_>,
) -> Option<HirExpr> {
    // The intent methods are arithmetic nodes, not calls: they have no stdlib
    // symbol, so they are read before the table that maps a name to one.
    if call.receiver.ty.is_integer() {
        if let Some(intent) = integer_intent(call.method) {
            return Some(integer_intents::lower(ctx, intent, call));
        }
    }
    let (fn_name, ret_ty) = primitive_methods::numeric_method(&call.receiver.ty, call.method)?;
    let mut lowered = call.into_free_fn(fn_name, ret_ty).lower(ctx)?;
    // The method's identity is known here and nowhere later: past this point
    // the call names a stdlib function like any other.
    if let HirExprKind::Call(payload) = &mut lowered.kind {
        payload
            .effect
            .set_vector_math(VectorMath::of_method(fn_name));
        payload
            .effect
            .set_int_extremum(IntExtremum::of_method(fn_name));
    }
    Some(lowered)
}

/// Lower a built-in property that resolves to a stdlib free-function call on
/// the receiver alone (no extra args) — `string.length` →
/// `__stringLength(receiver)`. The property counterpart of
/// [`try_string_method`], shared with the member-access lowering
/// (`hir_builder::expr::access_grp::access`).
///
/// `None` when the stdlib helper isn't in scope (bootstrap / prelude-less
/// harness), letting the caller surface the field-lookup error.
pub(crate) fn lower_property_call(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    fn_name: &'static str,
    ret_ty: HirType,
    span: Span,
) -> Option<HirExpr> {
    FreeFnCall {
        receiver,
        fn_name,
        ret_ty,
        extra_args: Vec::new(),
        span,
        callee_span: span,
    }
    .lower(ctx)
}

/// A `receiver.method(args)` call on a primitive receiver, with its arguments
/// already lowered.
pub(crate) struct PrimitiveMethodCall<'a> {
    pub(crate) receiver: HirExpr,
    pub(crate) method: &'a str,
    pub(crate) method_span: Span,
    pub(crate) extra_args: Vec<HirExpr>,
    pub(crate) span: Span,
}

impl<'a> PrimitiveMethodCall<'a> {
    fn into_free_fn(self, fn_name: &'a str, ret_ty: HirType) -> FreeFnCall<'a> {
        FreeFnCall {
            receiver: self.receiver,
            fn_name,
            ret_ty,
            extra_args: self.extra_args,
            span: self.span,
            callee_span: self.method_span,
        }
    }
}

/// A primitive method or property rewritten to a call of the stdlib free
/// function that implements it, the receiver leading the arguments.
struct FreeFnCall<'a> {
    receiver: HirExpr,
    fn_name: &'a str,
    ret_ty: HirType,
    extra_args: Vec<HirExpr>,
    span: Span,
    callee_span: Span,
}

impl FreeFnCall<'_> {
    fn lower(self, ctx: &mut LowerCtx) -> Option<HirExpr> {
        let FreeFnCall {
            receiver,
            fn_name,
            ret_ty,
            extra_args,
            span,
            callee_span,
        } = self;

        // Pull the stdlib helper into scope (no-op if already there).
        stdlib_class::synthesize(ctx, fn_name, span);

        // If the stdlib metadata didn't ship the helper (bootstrap /
        // test harness without prelude), bail and let the regular
        // method dispatch surface `method_not_found`.
        let fid = ctx.naming.ids.lookup_function(fn_name)?;
        let mut hir_args = Vec::with_capacity(1 + extra_args.len());
        hir_args.push(receiver);
        hir_args.extend(extra_args);

        // The regular call-site signature pass widens each argument to the
        // helper's declared param type; without it `s.byteAt(0)` would pass an
        // `i32` into an `i64` slot, which is invalid IR.
        signature::check_call_signature(ctx, fid, &mut hir_args, span);
        Some(ctx.make_call(
            span,
            ret_ty,
            HirCallTarget::Function(fid),
            hir_args,
            callee_span,
        ))
    }
}
