//! Method resolution + overload picking for `obj.method(args)` /
//! `ClassName.method(args)`.
//!
//! Both call shapes resolve a `(defining class, MethodId, FunctionId)`
//! triple by walking the receiver class's inheritance chain. Resolution
//! is split from the call-lowering proper (`method`) so the name/arg-type
//! matching rules live in one focused place: [`resolve_method`] is the
//! name-only lookup (constructor / super-call resolution), and
//! [`resolve_overload`] is the type-aware variant call sites use.

use axle_hir_core::ids::{FunctionId, MethodId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;

use crate::assignability::AssignContext;
use crate::hir_builder::ctx::{LowerCtx, Sight};

/// One resolved method: what to call, and how far it reaches.
///
/// The sight rides along rather than being looked up again by the caller,
/// because the table that holds it is keyed by *name* and what the caller
/// holds by then is a [`MethodId`] — a second lookup would be a second
/// chance to find a different entry.
#[derive(Debug, Clone, Copy)]
pub(in crate::hir_builder::expr::dispatch::calls) struct ResolvedMethod {
    /// The class that declares it, which may be a base of the receiver's.
    pub class: TypeId,
    pub method: MethodId,
    pub function: FunctionId,
    pub sight: Sight,
}

/// Look up a method on `class`, falling through to its base classes if
/// not declared locally. Returns the `(defining_class, MethodId,
/// FunctionId)` triple the codegen expects. Walking the chain here
/// (rather than copying base methods into derived tables at registration
/// time) keeps class_def order-independent: a derived class can be
/// declared before its base and still resolve its inherited methods.
///
/// The name-only door: a lookup with no argument list to score — a static
/// spelling before its arguments, the closeable check, a bounds probe. A
/// constructor or `super(…)` does not come through here: `choose_ctor` resolves
/// those and refuses an ambiguous set. [`resolve_overload`] is the type-aware
/// variant for call sites.
pub(in crate::hir_builder::expr::dispatch::calls) fn resolve_method(
    ctx: &LowerCtx,
    class: TypeId,
    method: &str,
) -> Option<ResolvedMethod> {
    // `base_chain` walks the inheritance chain most-derived-first,
    // already bounded against a cyclic `base` link.
    ctx.program.base_chain(class).find_map(|c| {
        let entry = ctx.naming.sigs.method_overloads(c, method)?.first()?;
        Some(ResolvedMethod {
            class: c,
            method: entry.method,
            function: entry.function,
            sight: entry.sight(c),
        })
    })
}

/// Resolve a method on `class` by name AND user-arg types. Walks the
/// inheritance chain. Returns the best-matching overload whose
/// user-visible parameter types accept the supplied `user_args` (the args
/// excluding the implicit receiver — uniform for both static and instance
/// methods), preferring an exact match over one reached by numeric
/// widening. When several overloads tie on score we pick the first (no
/// ambiguity detection); when none accept the args the caller falls
/// back to [`resolve_method`] for a generic "method not found" diagnostic.
///
/// The most-derived class in the chain that declares *any* accepting
/// overload wins — a derived overload shadows an inherited one of the same
/// name even if the inherited one would score better, matching normal
/// method-shadowing semantics.
///
/// `receiver_class` is the user-typed class identifier from the call site
/// (`ClassName.method(...)`); it is the slack-match fallback for
/// non-static methods whose declared `self` parameter type may not be
/// `User(class)` exactly after generic instantiation.
pub(in crate::hir_builder::expr::dispatch::calls) fn resolve_overload(
    ctx: &LowerCtx,
    class: TypeId,
    method: &str,
    receiver_class: TypeId,
    user_args: &[HirExpr],
) -> Option<ResolvedMethod> {
    // `base_chain` is bounded against a cyclic `base` link.
    ctx.program.base_chain(class).find_map(|c| {
        // Within one class, pick the tightest-scoring overload. `min_by_key`
        // keeps the first entry on a score tie, preserving declaration order.
        ctx.naming
            .sigs
            .method_overloads(c, method)?
            .iter()
            .filter_map(|e| {
                method_match_score(ctx, e.function, receiver_class, user_args).map(|s| (s, e))
            })
            .min_by_key(|(score, _)| *score)
            .map(|(_, e)| ResolvedMethod {
                class: c,
                method: e.method,
                function: e.function,
                sight: e.sight(c),
            })
    })
}

/// How tightly a candidate overload accepts a set of arguments: an exact
/// (or subclass) match on every argument, versus a match that needed a
/// numeric widening on at least one.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::hir_builder) enum ArgMatch {
    /// Every user param matched the arg exactly (or by subclass).
    Exact,
    /// At least one arg matched only through numeric widening
    /// (`i32 → i64`, `i32 → f64`, …).
    Widened,
}

/// `Some(score)` when `fn_id`'s user-visible params accept `user_args`,
/// where a lower score is a tighter match (`Exact` < `Widened`); `None`
/// when any argument is incompatible even with widening.
///
/// For instance methods, `func.params[0]` is the `self` receiver — the
/// owning class already filtered the candidate set through the
/// `method_tables` lookup keyed by `class`, so the receiver is not
/// re-validated here — and the user-visible params start at index 1. For
/// static methods every entry in `func.params` is a user param.
fn method_match_score(
    ctx: &LowerCtx,
    fn_id: FunctionId,
    _receiver_class: TypeId,
    user_args: &[HirExpr],
) -> Option<ArgMatch> {
    let func = ctx.program.functions.get(fn_id.0 as usize)?;
    let skip = if func.kind.is_static_method() { 0 } else { 1 };
    let user_params: Vec<&HirType> = func.params.iter().skip(skip).map(|p| &p.ty).collect();
    if user_params.len() != user_args.len() {
        return None;
    }
    let mut score = ArgMatch::Exact;
    for (param_ty, arg) in user_params.iter().zip(user_args.iter()) {
        match arg_compatibility(ctx, param_ty, &arg.ty) {
            Some(ArgMatch::Exact) => {}
            Some(ArgMatch::Widened) => score = ArgMatch::Widened,
            None => return None,
        }
    }
    Some(score)
}

/// Classify how `arg` fits where the overload's parameter declares
/// `param`. Identity or subclass (a `Derived` arg for a `Base` param) is
/// [`ArgMatch::Exact`]; a numeric widening the downstream signature check
/// would accept (`i32 → i64`, …) is [`ArgMatch::Widened`] — a looser but
/// still valid match; anything else is `None`. Two *unrelated* classes
/// never match — picking such an overload would miscompile the call.
///
/// The one door that decides whether an argument fits an overload's parameter:
/// method overloads rank by it, and `new` constructors accept by it
/// (`mem::ctor_check`), so the nullability layer is read the same way by both.
pub(in crate::hir_builder) fn arg_compatibility(
    ctx: &LowerCtx,
    param: &HirType,
    arg: &HirType,
) -> Option<ArgMatch> {
    if types_compatible(ctx, param, arg) {
        return Some(ArgMatch::Exact);
    }
    // A widening the call-argument assignability rule accepts (e.g. an
    // `i32` operand into an `i64` slot) is a valid — but looser — overload
    // match, so an exact overload of the same name is still preferred.
    if ctx.is_assignable_in(arg, param, AssignContext::CallArgument) {
        return Some(ArgMatch::Widened);
    }
    None
}

/// Is `arg` an exact-or-subclass match where the overload's parameter
/// declares `param`? Two *unrelated* classes never match.
///
/// Nullability is part of the match: `peel_class_id` strips a `Nullable`, so
/// without this guard `C | null` would compare as `C` and an argument that may
/// be null would score exact against a non-nullable parameter — the two
/// overloads tie and declaration order decides. The layer is compared before
/// the class chain, which then decides only once the nullability agrees.
fn types_compatible(ctx: &LowerCtx, param: &HirType, arg: &HirType) -> bool {
    if is_nullable(param) != is_nullable(arg) {
        return false;
    }
    match (param.peel_class_id(), arg.peel_class_id()) {
        (Some(param_cls), Some(arg_cls)) => ctx.is_subclass_or_same(arg_cls, param_cls),
        // Non-class shapes (primitives, arrays, …) match on identity.
        _ => param == arg,
    }
}

/// `true` when `ty` carries the null layer — a layer `peel_class_id` removes.
fn is_nullable(ty: &HirType) -> bool {
    matches!(ty, HirType::Nullable(_))
}
