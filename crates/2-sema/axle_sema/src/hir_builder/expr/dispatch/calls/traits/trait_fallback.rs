//! Trait-provided method fallbacks for value-receiver dispatch.
//!
//! When a method call doesn't resolve to a class method table entry, the
//! method may still be supplied by a trait the receiver's type satisfies:
//!
//! * an impl-block arm ([`try_impl_method`]), or
//! * a trait *default body* grafted onto the receiver's class because the
//!   class omitted the method ([`try_trait_default_method`]).
//!
//! Both resolve to a static `HirCallTarget::Function` call passing the
//! receiver as the leading `self` argument, so codegen needs no special
//! case (CONV-001). They are read off the program-side tables sema stamped
//! (`impl_methods` / `trait_default_impls`).

use axle_diagnostics::Span;
use axle_hir::program::collect_trait_closure;
use axle_hir::{HirCallTarget, HirExpr, HirType, HirTypeDef, TypeId};

use super::trait_dispatch;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::args::signature::check_call_signature_subst;
use crate::hir_builder::expr::dispatch::calls::method::struct_receiver::value_receiver_as_ptr;
use crate::hir_builder::expr::dispatch::calls::CalledMethod;

/// Resolve `recv.method(extra)` to the receiver's impl-block body. Returns a
/// static `Function` call passing the receiver as the leading `self`
/// argument. The receiver and args are cloned only on a hit.
pub(crate) fn try_impl_method(
    ctx: &mut LowerCtx,
    recv: &HirExpr,
    method: &str,
    extra: &[HirExpr],
    span: Span,
) -> Option<HirExpr> {
    let receiver_ty = match &recv.ty {
        HirType::HeapOwned(inner) | HirType::HeapShared(inner) => inner.as_ref(),
        other => other,
    };
    let fid = ctx.program.receiver_impl_method(receiver_ty, method)?;
    let receiver = value_receiver_as_ptr(ctx, recv.clone());
    let ret = ctx.program.function(fid).return_type.clone();
    let mut call_args = Vec::with_capacity(extra.len() + 1);
    call_args.push(receiver);
    call_args.extend(extra.iter().cloned());
    check_call_signature_subst(ctx, fid, &mut call_args, span, &[]);
    Some(ctx.make_call(span, ret, HirCallTarget::Function(fid), call_args, span))
}

/// Resolve `recv.method(args)` where `recv` has a generic type-parameter
/// type `TypeParam(idx)` whose bound (declared on the enclosing class, e.g.
/// `class W<T : Marker>`) names `method`. Dispatches against the bound trait's
/// contract via the shared `trait_method_call`. In the un-instantiated
/// template this only needs to type-check; at a concrete monomorphisation the
/// receiver is substituted and dispatches to the concrete type's method.
pub(crate) fn try_bound_param_method(
    ctx: &mut LowerCtx,
    idx: usize,
    receiver: &HirExpr,
    site: CalledMethod<'_>,
) -> Option<HirExpr> {
    let method = site.method;
    let class = ctx.fn_ctx.current_class?;
    let bounds = ctx.generics.param_bounds.get(&class)?.get(idx)?.clone();
    let trait_id = bounds.into_iter().find(|&tid| {
        let mut closure = Vec::new();
        collect_trait_closure(&ctx.program, tid, &mut closure);
        closure.iter().any(|&t| {
            matches!(ctx.program.type_def(t),
                HirTypeDef::Trait { methods, .. } if methods.iter().any(|m| m.name == method))
        })
    })?;
    Some(trait_dispatch::trait_method_call(
        ctx,
        receiver.clone(),
        trait_id,
        site,
    ))
}

/// Resolve `recv.method(extra)` to a trait default body grafted onto the
/// receiver's class (or a base in its chain) when no class method of that
/// name resolved. Returns a static `Function` call with the receiver as the
/// leading `self` argument — the class-side analog of `try_impl_method`.
/// `call_args` is already `[receiver, ...user args]`.
pub(crate) fn try_trait_default_method(
    ctx: &mut LowerCtx,
    receiver_class_id: Option<TypeId>,
    method: &str,
    call_args: Vec<HirExpr>,
    span: Span,
) -> Option<HirExpr> {
    let class_id = receiver_class_id?;
    // The shared chain lookup the RTTI vtable build also uses, so static and
    // trait-typed dispatch of the same defaulted method land on one body.
    let fid = ctx.program.trait_default_impl_for(class_id, method)?;
    let ret = ctx.program.function(fid).return_type.clone();
    Some(ctx.make_call(span, ret, HirCallTarget::Function(fid), call_args, span))
}
