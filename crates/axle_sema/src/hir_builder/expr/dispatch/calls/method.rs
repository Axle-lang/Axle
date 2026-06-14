//! `obj.method(args)` — instance + static method-call lowering and
//! overload resolution.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_diagnostics::Span;
use axle_hir::{
    FunctionId, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirType, MethodId, TypeId,
};

use super::return_ty::fn_return_type;
use super::signature::{check_call_signature, check_call_signature_subst};
use super::{primitives, task_methods, vector_builtins, weak_call};

pub(crate) fn method_call(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    method: &str,
    method_span: Span,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // Static-style dispatch : `ClassName.method(args)`. When the
    // receiver is a bare identifier that names a known class
    // (rather than a value), route to the static path. For classes
    // in `[builtin_classes]`, a matching `__`-prefixed `BuiltinId`
    // routes through codegen's typed-variadic dispatch instead of
    // per-overload FFI symbols.
    if let ExpressionKind::Identifier(name) = &object.kind {
        // `Shared::wrap(x)` / `Shared::try_unwrap(s)` are compiler
        // intrinsics that move ownership across the `own ↔
        // Shared<T>` boundary. They lower to dedicated HIR variants
        // — codegen turns them into `axle_shared_alloc` + memcpy +
        // `libc::free` (wrap) and speculative
        // `axle_refcount_decrement` + diamond (try_unwrap).
        if name == "Shared" {
            if let Some(call) = shared_transition_call(ctx, method, args, span) {
                return call;
            }
        }
        // `Weak::upgrade(w)` — recover a `Shared<T>` if the payload is
        // still alive (`axle_weak_upgrade`), mirroring the `Shared::*`
        // intrinsics above.
        if name == "Weak" {
            if let Some(call) = weak_call::weak_transition_call(ctx, method, args, span) {
                return call;
            }
        }
        // SIMD vector receiver: `f32x8.splat(0.0)`, `i32x4.fma(...)` etc.
        // Detected by name shape (parse_simd_vec_name) and dispatched
        // to a dedicated module that emits HirCallTarget::VectorBuiltin
        // — see `vector_builtins.rs` for per-op arity/type checks.
        if let Some(call) = vector_builtins::try_vector_method(ctx, name, method, args, span) {
            return call;
        }
        if ctx.stdlib_meta.prelude.builtin_classes.contains_key(name) {
            if let Some(id) = axle_hir::builtins::id_for_method(method) {
                ctx.note_builtin_usage(id);
                let hir_args: Vec<HirExpr> =
                    args.iter().map(|a| convert_expression(ctx, a)).collect();
                // Type the call by the builtin's real return shape — a flat
                // `Unit` corrupts typechecks on value-returning builtins.
                let ret_ty = axle_hir::builtins::return_type_for(id).unwrap_or(HirType::Unit);
                return ctx.make_expr(
                    span,
                    ret_ty,
                    HirExprKind::Call(HirCallExpr {
                        target: HirCallTarget::Builtin(id),
                        args: hir_args,
                        callee_span: method_span,
                        effect: Default::default(),
                    }),
                );
            }
        }
        if let Some(class_id) = ctx.naming.ids.lookup_type(name) {
            return static_method_call(ctx, class_id, method, method_span, args, span);
        }
    }
    let receiver = convert_expression(ctx, object);
    // Task / Future receivers — the two concurrency worlds expose a
    // verb each: a `Task<T>` is joined (`.join()`, one-shot) or
    // peeked (`.isAlive()`); a `Future<T>` is awaited, so `.join()`
    // on one gets the cross-world hint. Sits before the primitive
    // and User-class paths.
    if matches!(receiver.ty, HirType::Task(_) | HirType::Future(_)) {
        return task_methods::concurrency_method_call(ctx, receiver, method, args, span);
    }
    // Primitive-receiver method dispatch — `"abc".length()` routes
    // to the `stringLength` free fn, `42.toString()` routes to
    // `i32ToString`, etc. Sits before User-class resolution so
    // primitive-typed receivers don't fall through to
    // `method_not_found`.
    let is_string_receiver = matches!(receiver.ty, HirType::String);
    let is_numeric_receiver = matches!(
        receiver.ty,
        HirType::I32 | HirType::I64 | HirType::F64 | HirType::Bool
    );
    if is_string_receiver || is_numeric_receiver {
        let recv_ty = receiver.ty.clone();
        let extra: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
        let result = if is_string_receiver {
            primitives::try_string_method(ctx, receiver, method, method_span, extra, span)
        } else {
            primitives::try_numeric_method(ctx, receiver, method, method_span, extra, span)
        };
        if let Some(call) = result {
            return call;
        }
        // Hitting this path means the method isn't in the primitive
        // table; emit the regular method-not-found diagnostic.
        let recv_ty_str = ctx.pretty_type(&recv_ty);
        ctx.err(SemanticError::method_not_found(&recv_ty_str, method, span));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    }
    // Peel the receiver type to a concrete `User(TypeId)` so we can
    // look up the method table for that class. Anything else — a
    // primitive, array, lambda, unknown — falls back to the
    // placeholder (class=0, method=0); codegen turns that into a
    // dispatch error rather than a silent miscompile.
    // Look up the method on the receiver's concrete class, then
    // walk the `extends` chain if the class didn't declare it
    // locally — so `derived.handle()` calls `Base::handle` when
    // the derived class inherits without overriding.
    // Convert args first so overload resolution can match on
    // their HIR types.
    let user_hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    let resolution = receiver.ty.peel_class_id().and_then(|id| {
        resolve_overload(ctx, id, method, id, &user_hir_args)
            .or_else(|| resolve_method(ctx, id, method))
    });
    // Rebuild the full arg list now that resolution has decided
    // which method this is. Instance methods get the receiver
    // prepended; static methods (rare on a value receiver — would
    // mean the user wrote `value.staticMethod()` — accept it the
    // same way `ClassName.staticMethod()` does) just take the
    // user args.
    let is_static = resolution
        .as_ref()
        .and_then(|(_, _, fn_id)| ctx.program.functions.get(fn_id.0 as usize))
        .map(|f| f.kind.is_static_method())
        .unwrap_or(false);
    let prelim_args: Vec<HirExpr> = if is_static {
        user_hir_args
    } else {
        std::iter::once(receiver.clone())
            .chain(user_hir_args)
            .collect()
    };
    let (class, method_id, fn_id) = match resolution {
        Some(r) => r,
        None => {
            let recv_ty = ctx.pretty_type(&receiver.ty);
            ctx.err(SemanticError::method_not_found(&recv_ty, method, span));
            ctx.walk_args_for_errors(args);
            return ctx.make_error(span, HirType::Unit);
        }
    };
    // Generic-class instantiation: substitute TypeParam(i) →
    // receiver's type_args[i] in the method signature before
    // typechecking + computing the call's return type. Empty
    // `subst` (non-generic class or in-template usage) is a no-op
    // through `check_call_signature_subst`.
    let subst =
        crate::hir_builder::stdlib_class::method_substitution(ctx, class).unwrap_or_default();
    let raw_ret = fn_return_type(ctx, fn_id);
    let ty = if subst.is_empty() {
        raw_ret
    } else {
        crate::hir_builder::stdlib_class::substitute(&raw_ret, &subst)
    };
    let mut hir_args = prelim_args;
    // Arity + arg-type checks against the method's full signature
    // (params[0] is the implicit `self`, mirrored by `hir_args[0]`).
    check_call_signature_subst(ctx, fn_id, &mut hir_args, span, &subst);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Method {
                class,
                method: method_id,
            },
            args: hir_args,
            callee_span: method_span,
            effect: Default::default(),
        }),
    )
}

/// `ClassName.method(args)` — static-style dispatch. Desugars to
/// `(new ClassName()).method(args)` : a fresh zero-arg
/// allocation drives the receiver, the regular method dispatch
/// handles the rest. Allocation is cheap (an i32 handle) and the
/// underlying class methods (e.g. `Console`) ignore the handle
/// since they act on process-wide stdio state.
/// Compiler-intrinsic dispatch for `Shared::wrap(x)` and
/// `Shared::try_unwrap(s)`. Both move ownership across the `own
/// ↔ Shared<T>` boundary. Returns `Some(expr)` when the
/// (method, args) shape matches ; `None` when sema should fall
/// through to the regular static-method path (no `Shared` class
/// exists in the user table today, so a `None` would surface as
/// a `method_not_found` diagnostic — letting that happen rather
/// than recognising a bogus shape silently).
fn shared_transition_call(
    ctx: &mut LowerCtx,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    match method {
        "wrap" => {
            if args.len() != 1 {
                ctx.err(SemanticError::shared_wrap_arity(args.len(), span));
                ctx.walk_args_for_errors(args);
                return Some(ctx.make_error(span, HirType::Unit));
            }
            let inner = convert_expression(ctx, &args[0]);
            // The wrapped payload's element type is the operand's
            // type — sema validates that the operand is actually
            // `own T` (i.e. `HeapOwned(T)`) further down the
            // ownership walker. The result type is `Shared<T>` =
            // `HeapShared(T)`.
            let elem_ty = match &inner.ty {
                HirType::HeapOwned(inner_ty) => (**inner_ty).clone(),
                // The walker will surface a typed diagnostic ; for
                // the HIR we still produce a Shared<T> wrapper
                // around the operand's surface type so downstream
                // typechecks see a coherent shape.
                other => other.clone(),
            };
            let result_ty = HirType::HeapShared(Box::new(elem_ty));
            Some(ctx.make_expr(span, result_ty, HirExprKind::ShareOwned(Box::new(inner))))
        }
        "try_unwrap" => {
            if args.len() != 1 {
                ctx.err(SemanticError::shared_try_unwrap_arity(args.len(), span));
                ctx.walk_args_for_errors(args);
                return Some(ctx.make_error(span, HirType::Unit));
            }
            let inner = convert_expression(ctx, &args[0]);
            let owned_ty = match &inner.ty {
                HirType::HeapShared(inner_ty) => (**inner_ty).clone(),
                other => other.clone(),
            };
            let result_ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(owned_ty))));
            Some(ctx.make_expr(
                span,
                result_ty,
                HirExprKind::TryUnwrapShared(Box::new(inner)),
            ))
        }
        "downgrade" => {
            if args.len() != 1 {
                ctx.err(SemanticError::shared_downgrade_arity(args.len(), span));
                ctx.walk_args_for_errors(args);
                return Some(ctx.make_error(span, HirType::Unit));
            }
            let inner = convert_expression(ctx, &args[0]);
            // `Shared.downgrade(s)` — operand is `Shared<T>`
            // (`HeapShared`); the result is `Weak<T>` (`HeapWeak`),
            // aliasing the same refcount block. `s` stays live.
            let elem_ty = match &inner.ty {
                HirType::HeapShared(inner_ty) => (**inner_ty).clone(),
                other => other.clone(),
            };
            let result_ty = HirType::HeapWeak(Box::new(elem_ty));
            Some(ctx.make_expr(span, result_ty, HirExprKind::Downgrade(Box::new(inner))))
        }
        _ => None,
    }
}

fn static_method_call(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    method: &str,
    method_span: Span,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // Convert user args first — they are the same in both the
    // static and the instance dispatch shapes. Receiver synthesis
    // only happens once we know the resolved method is an instance
    // method (`StaticMethod` kinds skip it entirely).
    let user_hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();

    let resolution = resolve_overload(ctx, class_id, method, class_id, &user_hir_args)
        .or_else(|| resolve_method(ctx, class_id, method));
    let (class, method_id, fn_id) = match resolution {
        Some(r) => r,
        None => {
            let recv_ty = ctx.pretty_type(&HirType::User(class_id));
            ctx.err(SemanticError::method_not_found(&recv_ty, method, span));
            ctx.walk_args_for_errors(args);
            return ctx.make_error(span, HirType::Unit);
        }
    };
    let is_static = ctx
        .program
        .functions
        .get(fn_id.0 as usize)
        .map(|f| f.kind.is_static_method())
        .unwrap_or(false);
    let ty = fn_return_type(ctx, fn_id);
    let mut hir_args = if is_static {
        // `static fn` — no implicit receiver. The Call's args are
        // exactly the user args, matching the FFI / Axle signature.
        user_hir_args
    } else {
        // Instance method — synthesise `new ClassName()` as the
        // receiver. Real allocation; the class is expected to have
        // a zero-arg constructor so the call-site cost is one
        // handle table entry.
        let receiver = ctx.make_expr(
            span,
            HirType::User(class_id),
            HirExprKind::HeapAlloc(axle_hir::HirAllocation {
                ty: class_id,
                args: Vec::new(),
                strategy: axle_hir::HirAllocStrategy::default(),
            }),
        );
        std::iter::once(receiver).chain(user_hir_args).collect()
    };
    check_call_signature(ctx, fn_id, &mut hir_args, span);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Method {
                class,
                method: method_id,
            },
            args: hir_args,
            callee_span: method_span,
            effect: Default::default(),
        }),
    )
}

/// Look up a method on `class`, falling through to its base
/// classes if not declared locally. Returns the `(defining_class,
/// MethodId, FunctionId)` triple the codegen expects. Walking the
/// chain here (rather than copying base methods into derived
/// tables at registration time) keeps class_def order-independent:
/// a derived class can be declared before its base and still
/// resolve its inherited methods.
fn resolve_method(
    ctx: &LowerCtx,
    class: TypeId,
    method: &str,
) -> Option<(TypeId, MethodId, FunctionId)> {
    // First overload wins when the caller doesn't disambiguate by
    // arg types (constructor lookup, super-call resolution).
    // `resolve_overload` is the type-aware variant for call sites.
    // `base_chain` walks the inheritance chain most-derived-first,
    // already bounded against a cyclic `base` link.
    ctx.program.base_chain(class).find_map(|c| {
        let entry = ctx.naming.sigs.method_overloads(c, method)?.first()?;
        Some((c, entry.method, entry.function))
    })
}

/// Resolve a method on `class` by name AND user-arg types. Walks
/// the inheritance chain. Returns the unique overload whose
/// user-visible parameter types match the supplied `user_args`
/// (the args excluding the implicit receiver — uniform for both
/// static and instance methods). When multiple overloads match
/// we pick the first (no ambiguity detection yet) ; when none
/// match the caller falls back to `resolve_method` for a generic
/// "method not found" diagnostic.
///
/// `receiver_class` is the user-typed class identifier from the
/// call site (`ClassName.method(...)`); it is the slack-match
/// fallback for non-static methods whose declared `self`
/// parameter type may not be `User(class)` exactly after generic
/// instantiation.
fn resolve_overload(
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
/// `user_args` (the call-site args, excluding any implicit
/// receiver). For instance methods, `func.params[0]` is the
/// `self` receiver — checked separately against `receiver_class`
/// — and the user-visible params start at index 1. For static
/// methods, every entry in `func.params` is a user param, so the
/// receiver-skip is unnecessary. Compatibility is "exact match"
/// today — a future pass adds widening (i32 → i64, implicit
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
    // Instance methods carry `self` as `func.params[0]`; static
    // methods (or `Free`) don't. The receiver itself is implicit
    // at the call site for both shapes (the call-site dispatch
    // synthesises one when needed), so we only compare the user-
    // visible params against the user-visible args here. The
    // owning class has already filtered the candidate set through
    // the `method_tables` lookup keyed by `class`, so we don't
    // need to re-validate the receiver type here.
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

/// Is `arg` acceptable where the overload's parameter declares
/// `param`? Exact match plus subclass widening (a `Derived` arg
/// satisfies a `Base` param). Two *unrelated* classes never match —
/// that would pick the wrong overload and miscompile the call.
fn types_compatible(ctx: &LowerCtx, param: &HirType, arg: &HirType) -> bool {
    match (param.peel_class_id(), arg.peel_class_id()) {
        (Some(param_cls), Some(arg_cls)) => ctx.is_subclass_or_same(arg_cls, param_cls),
        // Non-class shapes (primitives, arrays, …) match on identity.
        _ => param == arg,
    }
}
