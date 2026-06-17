//! Method resolution + overload picking for `obj.method(args)` /
//! `ClassName.method(args)`.
//!
//! Both call shapes resolve a `(defining class, MethodId, FunctionId)`
//! triple by walking the receiver class's inheritance chain. Resolution
//! is split from the call-lowering proper (`method`) so the name/arg-type
//! matching rules live in one focused place: [`resolve_method`] is the
//! name-only lookup (constructor / super-call resolution), and
//! [`resolve_overload`] is the type-aware variant call sites use.

use crate::hir_builder::ctx::LowerCtx;
use axle_hir::{FunctionId, HirExpr, HirType, MethodId, TypeId};

/// Look up a method on `class`, falling through to its base classes if
/// not declared locally. Returns the `(defining_class, MethodId,
/// FunctionId)` triple the codegen expects. Walking the chain here
/// (rather than copying base methods into derived tables at registration
/// time) keeps class_def order-independent: a derived class can be
/// declared before its base and still resolve its inherited methods.
pub(super) fn resolve_method(
    ctx: &LowerCtx,
    class: TypeId,
    method: &str,
) -> Option<(TypeId, MethodId, FunctionId)> {
    // First overload wins when the caller doesn't disambiguate by arg
    // types (constructor lookup, super-call resolution).
    // `resolve_overload` is the type-aware variant for call sites.
    // `base_chain` walks the inheritance chain most-derived-first,
    // already bounded against a cyclic `base` link.
    ctx.program.base_chain(class).find_map(|c| {
        let entry = ctx.naming.sigs.method_overloads(c, method)?.first()?;
        Some((c, entry.method, entry.function))
    })
}

/// Resolve a method on `class` by name AND user-arg types. Walks the
/// inheritance chain. Returns the unique overload whose user-visible
/// parameter types match the supplied `user_args` (the args excluding the
/// implicit receiver — uniform for both static and instance methods).
/// When multiple overloads match we pick the first (no ambiguity
/// detection yet); when none match the caller falls back to
/// [`resolve_method`] for a generic "method not found" diagnostic.
///
/// `receiver_class` is the user-typed class identifier from the call site
/// (`ClassName.method(...)`); it is the slack-match fallback for
/// non-static methods whose declared `self` parameter type may not be
/// `User(class)` exactly after generic instantiation.
pub(super) fn resolve_overload(
    ctx: &LowerCtx,
    class: TypeId,
    method: &str,
    receiver_class: TypeId,
    user_args: &[HirExpr],
) -> Option<(TypeId, MethodId, FunctionId)> {
    // `base_chain` is bounded against a cyclic `base` link.
    ctx.program.base_chain(class).find_map(|c| {
        let entry = ctx
            .naming
            .sigs
            .method_overloads(c, method)?
            .iter()
            .find(|e| method_matches_args(ctx, e.function, receiver_class, user_args))?;
        Some((c, entry.method, entry.function))
    })
}

/// Compare the user-visible parameter types of `fn_id` against
/// `user_args` (the call-site args, excluding any implicit receiver). For
/// instance methods, `func.params[0]` is the `self` receiver — checked
/// separately against `receiver_class` — and the user-visible params
/// start at index 1. For static methods, every entry in `func.params` is
/// a user param, so the receiver-skip is unnecessary. Compatibility is
/// "exact match" today — a future pass adds widening (i32 → i64, implicit
/// string coercion) here.
fn method_matches_args(
    ctx: &LowerCtx,
    fn_id: FunctionId,
    _receiver_class: TypeId,
    user_args: &[HirExpr],
) -> bool {
    let Some(func) = ctx.program.functions.get(fn_id.0 as usize) else {
        return false;
    };
    // Instance methods carry `self` as `func.params[0]`; static methods
    // (or `Free`) don't. The receiver itself is implicit at the call site
    // for both shapes (the call-site dispatch synthesises one when
    // needed), so we only compare the user-visible params against the
    // user-visible args here. The owning class has already filtered the
    // candidate set through the `method_tables` lookup keyed by `class`,
    // so we don't need to re-validate the receiver type here.
    let skip = if func.kind.is_static_method() { 0 } else { 1 };
    let user_params: Vec<&HirType> = func.params.iter().skip(skip).map(|p| &p.ty).collect();
    if user_params.len() != user_args.len() {
        return false;
    }
    for (param_ty, arg) in user_params.iter().zip(user_args.iter()) {
        if !types_compatible(ctx, param_ty, &arg.ty) {
            return false;
        }
    }
    true
}

/// Is `arg` acceptable where the overload's parameter declares `param`?
/// Exact match plus subclass widening (a `Derived` arg satisfies a `Base`
/// param). Two *unrelated* classes never match — that would pick the
/// wrong overload and miscompile the call.
fn types_compatible(ctx: &LowerCtx, param: &HirType, arg: &HirType) -> bool {
    match (param.peel_class_id(), arg.peel_class_id()) {
        (Some(param_cls), Some(arg_cls)) => ctx.is_subclass_or_same(arg_cls, param_cls),
        // Non-class shapes (primitives, arrays, …) match on identity.
        _ => param == arg,
    }
}
