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

pub fn method_call(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // Static-style dispatch : `ClassName.method(args)`. When the
    // receiver is a bare identifier that names a known class
    // (rather than a value), route to the static path. If the
    // class is listed under `[builtin_classes]` in the stdlib
    // prelude AND the method name matches a `BuiltinId`, the
    // call lowers through the codegen's typed-variadic dispatch
    // (no per-overload FFI symbols required). The mapping is
    // purely data-driven — the receiver class names live in
    // `prelude.toml`, sema derives everything else.
    if let ExpressionKind::Identifier(name) = &object.kind {
        if ctx.stdlib_meta.prelude.builtin_classes.contains_key(name) {
            if let Some(id) = axle_hir::builtins::id_for(method) {
                let hir_args: Vec<HirExpr> =
                    args.iter().map(|a| convert_expression(ctx, a)).collect();
                return ctx.make_expr(
                    span,
                    HirType::Unit,
                    HirExprKind::Call(HirCallExpr {
                        target: HirCallTarget::Builtin(id),
                        args: hir_args,
                    }),
                );
            }
        }
        if let Some(class_id) = ctx.naming.ids.lookup_type(name) {
            return static_method_call(ctx, class_id, method, args, span);
        }
    }
    let receiver = convert_expression(ctx, object);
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
            super::primitives::try_string_method(ctx, receiver, method, extra, span)
        } else {
            super::primitives::try_numeric_method(ctx, receiver, method, extra, span)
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
    // placeholder (class=0, method=0). Codegen will emit a dispatch
    // error that matches the legacy behaviour.
    // Look up the method on the receiver's concrete class, then
    // walk the `extends` chain if the class didn't declare it
    // locally — so `derived.handle()` calls `Base::handle` when
    // the derived class inherits without overriding.
    // Convert args first so overload resolution can match on
    // their HIR types.
    let prelim_args: Vec<HirExpr> = std::iter::once(receiver.clone())
        .chain(args.iter().map(|a| convert_expression(ctx, a)))
        .collect();
    let resolution =
        crate::hir_builder::expr::access::receiver_type_id(&receiver.ty).and_then(|id| {
            resolve_overload(ctx, id, method, &prelim_args)
                .or_else(|| resolve_method(ctx, id, method))
        });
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
        }),
    )
}

/// `ClassName.method(args)` — static-style dispatch. Desugars to
/// `(new ClassName()).method(args)` : a fresh zero-arg
/// allocation drives the receiver, the regular method dispatch
/// handles the rest. Allocation is cheap (an i32 handle) and the
/// underlying class methods (e.g. `Console`) ignore the handle
/// since they act on process-wide stdio state.
fn static_method_call(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // Synthesised receiver : `new ClassName()` — a zero-arg ctor
    // call typed as `User(class_id)`. Real allocation; the class
    // is expected to have a zero-arg constructor so the call-site
    // cost is one handle table entry.
    let receiver = ctx.make_expr(
        span,
        HirType::User(class_id),
        HirExprKind::HeapAlloc(axle_hir::HirAllocation {
            ty: class_id,
            args: Vec::new(),
        }),
    );
    let prelim_args: Vec<HirExpr> = std::iter::once(receiver)
        .chain(args.iter().map(|a| convert_expression(ctx, a)))
        .collect();

    let resolution = resolve_overload(ctx, class_id, method, &prelim_args)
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
    let ty = fn_return_type(ctx, fn_id);
    let mut hir_args = prelim_args;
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
    if let Some(entries) = ctx
        .naming
        .sigs
        .method_tables
        .get(&class)
        .and_then(|m| m.get(method))
    {
        if let Some(entry) = entries.first() {
            return Some((class, entry.method, entry.function));
        }
    }
    let base = ctx
        .program
        .types
        .get(class.0 as usize)
        .and_then(|(_, def)| match def {
            axle_hir::HirTypeDef::Class { base, .. } => *base,
            _ => None,
        })?;
    resolve_method(ctx, base, method)
}

/// Resolve a method on `class` by name AND user-arg types. Walks
/// the inheritance chain. Returns the unique overload whose
/// non-`self` parameter types match the supplied `args`. When
/// multiple overloads match we pick the first (no ambiguity
/// detection yet) ; when none match the caller falls back to
/// `resolve_method` for a generic "method not found" diagnostic.
fn resolve_overload(
    ctx: &LowerCtx,
    class: TypeId,
    method: &str,
    args: &[HirExpr],
) -> Option<(TypeId, MethodId, FunctionId)> {
    if let Some(entries) = ctx
        .naming
        .sigs
        .method_tables
        .get(&class)
        .and_then(|m| m.get(method))
    {
        for entry in entries {
            if method_matches_args(ctx, entry.function, args) {
                return Some((class, entry.method, entry.function));
            }
        }
    }
    let base = ctx
        .program
        .types
        .get(class.0 as usize)
        .and_then(|(_, def)| match def {
            axle_hir::HirTypeDef::Class { base, .. } => *base,
            _ => None,
        })?;
    resolve_overload(ctx, base, method, args)
}

/// Compare the user-visible parameter types of `fn_id` against
/// `args` (the args excluding the implicit `self` receiver) to
/// decide if the overload is compatible. Compatibility is "exact
/// match" today — a future pass adds widening (i32 → i64,
/// implicit string coercion) here.
fn method_matches_args(ctx: &LowerCtx, fn_id: FunctionId, args: &[HirExpr]) -> bool {
    let Some(func) = ctx.program.functions.get(fn_id.0 as usize) else {
        return false;
    };
    // `func.params[0]` is the implicit receiver — skip it; user-
    // visible params start at index 1.
    let user_params: Vec<&HirType> = func.params.iter().skip(1).map(|p| &p.ty).collect();
    if user_params.len() != args.len().saturating_sub(1) {
        return false;
    }
    // `args[0]` is the (synthesised or real) receiver, also
    // skipped here.
    for (param_ty, arg) in user_params.iter().zip(args.iter().skip(1)) {
        if !types_compatible(param_ty, &arg.ty) {
            return false;
        }
    }
    true
}

fn types_compatible(param: &HirType, arg: &HirType) -> bool {
    if param == arg {
        return true;
    }
    // Allow `User(_)` receivers to be slack — different stdlib
    // handle classes resolve via assignability rather than exact
    // equality elsewhere in sema.
    matches!((param, arg), (HirType::User(_), HirType::User(_)))
}
