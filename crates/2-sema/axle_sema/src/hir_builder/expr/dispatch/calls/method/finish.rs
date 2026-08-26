//! The resolution tail shared by both method-call shapes.
//!
//! `obj.method(args)` and `ClassName::method(args)` differ on exactly one
//! axis — where the receiver comes from ([`ReceiverSource`]) — and agree on
//! everything after resolution: prepend the receiver for an instance method,
//! apply the receiver instantiation's generic substitution, check the
//! signature, and build the `HirCallTarget::Method` call. Keeping that tail in
//! one place is what stops the static path from quietly drifting away from the
//! instance one; it is also where an argument label is checked, since this is
//! the first point at which the callee is known.

use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::{FunctionId, HirCallTarget, HirExpr, HirExprKind, HirType, MethodId, TypeId};

use crate::hir_builder::expr::dispatch::calls::named_args;
use crate::hir_builder::expr::dispatch::calls::return_ty::fn_return_type;
use crate::hir_builder::expr::dispatch::calls::signature::check_call_signature_subst;
use crate::hir_builder::expr::dispatch::calls::struct_receiver::value_receiver_as_ptr;

/// Where the receiver value for a resolved method call comes from — the one
/// axis on which the instance (`obj.method()`) and static-style
/// (`ClassName::method()`) call tails differ. Everything downstream of
/// resolution is identical and lives in [`finish_method_call`].
pub(in crate::hir_builder::expr::dispatch::calls) enum ReceiverSource {
    /// A converted value receiver (`obj.method()`): prepended as `self` for an
    /// instance method, dropped for a static one.
    Value(HirExpr),
    /// The `ClassName::method()` desugar: a `new ClassName()` allocation is
    /// synthesised as the receiver, but only once the resolved method turns
    /// out to be an instance method — a static method needs no instance.
    SynthAlloc(TypeId),
}

/// Shared tail of both method-call shapes: given the resolved
/// `(defining class, MethodId, FunctionId)` triple and the receiver source,
/// prepend the receiver for an instance method, apply the receiver
/// instantiation's generic substitution to the return type and signature
/// check, and build the `HirCallTarget::Method` call.
///
/// `receiver_class_id` is the *concrete* receiver instantiation, never the
/// defining class (an inherited generic method is declared on a base, but the
/// `type_args` to substitute belong to the receiver). An empty substitution
/// (non-generic class, or a static-style call with no call-site `type_args`)
/// is a no-op — so the static path receives the same generic substitution as
/// the instance path through this single shared tail.
pub(in crate::hir_builder::expr::dispatch::calls) struct MethodCallSite<'a> {
    /// The resolved `(defining class, MethodId, FunctionId)` triple.
    pub resolved: (TypeId, MethodId, FunctionId),
    pub receiver: ReceiverSource,
    /// The *concrete* receiver instantiation — see the note above.
    pub receiver_class_id: Option<TypeId>,
    pub user_hir_args: Vec<HirExpr>,
    /// The argument labels this call was written with, by position; empty when
    /// it was written positionally. They travel separately from the parser to
    /// here because a method is picked by *overload*, which needs the argument
    /// types — so the callee is not known until the arguments are lowered.
    pub labels: &'a [named_args::Label],
    pub span: Span,
    pub method_span: Span,
}

pub(in crate::hir_builder::expr::dispatch::calls) fn finish_method_call(
    ctx: &mut LowerCtx,
    site: MethodCallSite<'_>,
) -> HirExpr {
    let MethodCallSite {
        resolved,
        receiver,
        receiver_class_id,
        user_hir_args,
        labels,
        span,
        method_span,
    } = site;
    let (class, method_id, fn_id) = resolved;
    let is_static = ctx
        .program
        .functions
        .get(fn_id.0 as usize)
        .map(|f| f.kind.is_static_method())
        .unwrap_or(false);
    if !labels.is_empty() {
        // A static method's parameters are all written; an instance method's
        // `params[0]` is the implicit `self`, which no argument corresponds to.
        let skip = usize::from(!is_static);
        let params = named_args::param_names_of(ctx, fn_id);
        let callee = ctx
            .program
            .functions
            .get(fn_id.0 as usize)
            .map(|f| f.name.clone())
            .unwrap_or_default();
        named_args::check(ctx, &callee, &params, skip, labels);
    }
    let mut hir_args: Vec<HirExpr> = if is_static {
        // A static method acts on no instance: a value receiver is dropped, a
        // synthesised one is never built.
        user_hir_args
    } else {
        let recv = match receiver {
            ReceiverSource::Value(r) => value_receiver_as_ptr(ctx, r),
            ReceiverSource::SynthAlloc(cid) => ctx.make_expr(
                span,
                HirType::User(cid),
                HirExprKind::HeapAlloc(axle_hir::HirAllocation {
                    ctor: Default::default(),
                    ty: cid,
                    args: Vec::new(),
                    strategy: axle_hir::HirAllocStrategy::default(),
                    unwind: Default::default(),
                    escape: Default::default(),
                }),
            ),
        };
        std::iter::once(recv).chain(user_hir_args).collect()
    };
    // Substitute TypeParam(i) → the receiver instantiation's type_args[i] in
    // the return type and the checked signature. Empty for a non-generic
    // class or a static-style call with no call-site type_args.
    let subst = receiver_class_id
        .and_then(|id| crate::hir_builder::stdlib_class::method_substitution(ctx, id))
        .unwrap_or_default();
    let raw_ret = fn_return_type(ctx, fn_id);
    let ty = if subst.is_empty() {
        raw_ret
    } else {
        crate::hir_builder::stdlib_class::substitute(&raw_ret, &subst)
    };
    // Arity + arg-type checks against the method's full signature
    // (params[0] is the implicit `self`, mirrored by `hir_args[0]`).
    check_call_signature_subst(ctx, fn_id, &mut hir_args, span, &subst);
    ctx.make_call(
        span,
        ty,
        HirCallTarget::Method {
            class,
            method: method_id,
        },
        hir_args,
        method_span,
    )
}
