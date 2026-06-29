//! Trait-provided method fallbacks for value-receiver dispatch.
//!
//! When a method call doesn't resolve to a class method table entry, the
//! method may still be supplied by a trait the receiver's type satisfies:
//!
//! * an `impl Self` branch (a primitive receiver dispatching a single-method
//!   trait — [`try_impl_self_method`]), or
//! * a trait *default body* grafted onto the receiver's class because the
//!   class omitted the method ([`try_trait_default_method`]).
//!
//! Both resolve to a static `HirCallTarget::Function` call passing the
//! receiver as the leading `self` argument, so codegen needs no special
//! case (CONV-001). They are read off the program-side tables sema stamped
//! (`impl_self_methods` / `trait_default_impls`).

use crate::hir_builder::ctx::LowerCtx;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::program::collect_trait_closure;
use axle_hir::{
    FunctionId, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirType, HirTypeDef,
    ImplSelfMethod, TypeId,
};

/// The `impl Self` value-self function id for a `(trait, receiver)` pair, or
/// `None` when no `impl Self` row declares a body for that exact receiver
/// type. The returned function takes the receiver as its leading by-value
/// `self` parameter and is called as a plain `HirCallTarget::Function`.
///
/// Shared with [`crate::hir_passes::prim_bound_dispatch`], which retargets a
/// cloned `TraitMethod` call whose receiver substituted to a primitive: a
/// primitive carries no `__type_id` header, so the RTTI path has no row and
/// the static `impl Self` body is the only dispatchable target. The slice is
/// `HirProgram::impl_self_methods`.
pub(crate) fn impl_self_fn_for(
    methods: &[ImplSelfMethod],
    trait_id: TypeId,
    receiver: &HirType,
) -> Option<FunctionId> {
    methods
        .iter()
        .find(|m| m.trait_id == trait_id && &m.receiver == receiver)
        .map(|m| m.function)
}

/// Resolve `recv.method(extra)` to a trait `impl Self` body when the
/// receiver's concrete type has one whose (single-method) trait names
/// `method`. Returns a static `Function` call passing the receiver as the
/// leading `self` argument. The receiver and args are cloned only on a hit
/// (the caller still owns them for the built-in fallback on a miss).
pub(super) fn try_impl_self_method(
    ctx: &mut LowerCtx,
    recv: &HirExpr,
    method: &str,
    extra: &[HirExpr],
    span: Span,
) -> Option<HirExpr> {
    let fid = ctx.program.impl_self_methods.iter().find_map(|m| {
        if m.receiver != recv.ty {
            return None;
        }
        let names_method = matches!(
            ctx.program.types.get(m.trait_id.0 as usize).map(|(_, d)| d),
            Some(HirTypeDef::Trait { methods, .. }) if methods.first().is_some_and(|im| im.name == method)
        );
        names_method.then_some(m.function)
    })?;
    let ret = ctx.program.function(fid).return_type.clone();
    let mut call_args = Vec::with_capacity(extra.len() + 1);
    call_args.push(recv.clone());
    call_args.extend(extra.iter().cloned());
    Some(ctx.make_expr(
        span,
        ret,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(fid),
            args: call_args,
            callee_span: span,
            effect: Default::default(),
        }),
    ))
}

/// Resolve `recv.method(args)` where `recv` has a generic type-parameter
/// type `TypeParam(idx)` whose bound (declared on the enclosing class, e.g.
/// `class W<T : Marker>`) names `method`. Dispatches against the bound trait's
/// contract via the shared `trait_method_call`. In the un-instantiated
/// template this only needs to type-check; at a concrete monomorphisation the
/// receiver is substituted and dispatches to the concrete type's method.
pub(super) fn try_bound_param_method(
    ctx: &mut LowerCtx,
    idx: usize,
    receiver: &HirExpr,
    method: &str,
    method_span: Span,
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    let class = ctx.fn_ctx.current_class?;
    let bounds = ctx.class_param_bounds.get(&class)?.get(idx)?.clone();
    let trait_id = bounds.into_iter().find(|&tid| {
        let mut closure = Vec::new();
        collect_trait_closure(&ctx.program, tid, &mut closure);
        closure.iter().any(|&t| {
            matches!(ctx.program.type_def(t),
                HirTypeDef::Trait { methods, .. } if methods.iter().any(|m| m.name == method))
        })
    })?;
    Some(super::trait_dispatch::trait_method_call(
        ctx,
        receiver.clone(),
        trait_id,
        method,
        method_span,
        args,
        span,
    ))
}

/// Resolve `recv.method(extra)` to a trait default body grafted onto the
/// receiver's class (or a base in its chain) when no class method of that
/// name resolved. Returns a static `Function` call with the receiver as the
/// leading `self` argument — the class-side analog of `try_impl_self_method`.
/// `call_args` is already `[receiver, ...user args]`.
pub(super) fn try_trait_default_method(
    ctx: &mut LowerCtx,
    receiver_class_id: Option<TypeId>,
    method: &str,
    call_args: Vec<HirExpr>,
    span: Span,
) -> Option<HirExpr> {
    let class_id = receiver_class_id?;
    let chain: Vec<TypeId> = ctx.program.base_chain(class_id).collect();
    let fid = ctx.program.trait_default_impls.iter().find_map(|d| {
        (d.method_name == method && chain.contains(&d.class_id)).then_some(d.function)
    })?;
    let ret = ctx.program.function(fid).return_type.clone();
    Some(ctx.make_expr(
        span,
        ret,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(fid),
            args: call_args,
            callee_span: span,
            effect: Default::default(),
        }),
    ))
}
