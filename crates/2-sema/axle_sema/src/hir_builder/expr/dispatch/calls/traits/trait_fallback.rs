//! Trait-provided method fallbacks when a class method table has no entry.
//!
//! Three paths supply the body:
//!
//! * an impl-block arm for a value receiver ([`try_impl_method`]);
//! * a bound type parameter's contract, kept as a `TraitMethod` call so the
//!   instantiation's type argument selects the body ([`try_bound_param_method`]);
//! * a trait *default body* grafted onto the receiver's class because the
//!   class omitted the method ([`try_trait_default_method`]).
//!
//! The impl-block and default paths resolve to a static
//! `HirCallTarget::Function` call passing the receiver as the leading `self`,
//! so codegen needs no special case (CONV-001). Both read the program-side
//! tables sema stamped (`impl_methods` / `trait_default_impls`).

use axle_diagnostics::Span;
use axle_hir::program::collect_trait_closure;
use axle_hir::{HirCallTarget, HirExpr, HirType, HirTypeDef, TypeId};

use super::trait_dispatch;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::args::signature::{
    coerce_call_args, LeadingReceiver,
};
use crate::hir_builder::expr::dispatch::calls::method::struct_receiver::value_receiver_as_ptr;
use crate::hir_builder::expr::dispatch::calls::CalledMethod;

/// Resolve `recv.method(extra)` to the receiver's impl-block body. Returns a
/// static `Function` call passing the receiver as the leading `self`
/// argument. The signature and return type are read off the trait contract, so
/// a row recorded before its body is lowered — a later arm of the same block —
/// is callable.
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
    let (fid, contract, receiver_param) = {
        let row = ctx.program.receiver_impl_row(receiver_ty, method)?;
        let contract = ctx.program.trait_method(row.trait_id, method)?.clone();
        let receiver_param = ctx.program.impl_receiver_param(&row.receiver);
        (row.function, contract, receiver_param)
    };
    let receiver = value_receiver_as_ptr(ctx, recv.clone());
    let mut call_args = Vec::with_capacity(extra.len() + 1);
    call_args.push(receiver);
    call_args.extend(extra.iter().cloned());
    let mut params = Vec::with_capacity(contract.params.len() + 1);
    params.push(receiver_param);
    params.extend(contract.params.iter().map(|p| p.ty.clone()));
    if call_args.len() != params.len() {
        ctx.err(SemanticError::wrong_argument_count(
            params.len(),
            call_args.len(),
            span,
        ));
        return Some(ctx.make_error(span, HirType::Error));
    }
    coerce_call_args(ctx, &params, &mut call_args, LeadingReceiver::Present);
    Some(ctx.make_call(
        span,
        contract.return_type,
        HirCallTarget::Function(fid),
        call_args,
        span,
    ))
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
///
/// The graft is reserved in pass 1, before the implementer is lowered, so its
/// function may still be a placeholder. When the reservation recorded the
/// trait, the signature and return type come from that contract; only a row
/// that could not name its trait falls back to the function itself.
pub(crate) fn try_trait_default_method(
    ctx: &mut LowerCtx,
    receiver_class_id: Option<TypeId>,
    method: &str,
    call_args: Vec<HirExpr>,
    span: Span,
) -> Option<HirExpr> {
    let class_id = receiver_class_id?;
    let (fid, contract) = {
        let row = ctx.program.trait_default_row(class_id, method)?;
        let contract = row.trait_id.and_then(|trait_id| {
            // A generic trait's contract names its parameters; the graft's own
            // body is the specialised one, so it stays the authority.
            let HirTypeDef::Trait { type_params, .. } = ctx.program.type_def(trait_id) else {
                return None;
            };
            if !type_params.is_empty() {
                return None;
            }
            ctx.program.trait_method(trait_id, method).cloned()
        });
        (row.function, contract)
    };
    let mut call_args = call_args;
    // A struct's graft reads `self` through a pointer, as its inherent methods
    // do; a class value already is one and an enum is passed by value.
    let receiver = call_args.first().cloned()?;
    call_args[0] = value_receiver_as_ptr(ctx, receiver);
    let Some(contract) = contract else {
        let ret = ctx.program.function(fid).return_type.clone();
        return Some(ctx.make_call(span, ret, HirCallTarget::Function(fid), call_args, span));
    };
    let receiver_ty = call_args[0].ty.clone();
    let receiver_param = ctx.program.impl_receiver_param(&receiver_ty);
    let mut params = Vec::with_capacity(contract.params.len() + 1);
    params.push(receiver_param);
    params.extend(contract.params.iter().map(|p| p.ty.clone()));
    if call_args.len() != params.len() {
        ctx.err(SemanticError::wrong_argument_count(
            params.len(),
            call_args.len(),
            span,
        ));
        return Some(ctx.make_error(span, HirType::Error));
    }
    coerce_call_args(ctx, &params, &mut call_args, LeadingReceiver::Present);
    Some(ctx.make_call(
        span,
        contract.return_type,
        HirCallTarget::Function(fid),
        call_args,
        span,
    ))
}
