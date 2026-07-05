//! `obj.method(args)` — instance + static method-call lowering and
//! overload resolution.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_diagnostics::Span;
use axle_hir::{FunctionId, HirCallTarget, HirExpr, HirExprKind, HirType, MethodId, TypeId};

use super::resolution::{resolve_method, resolve_overload};
use super::return_ty::fn_return_type;
use super::signature::check_call_signature_subst;
use super::struct_receiver::value_receiver_as_ptr;
use super::{primitives, shared_call, task_methods, vector_builtins, weak_call};

/// Lower `obj.method(args)` (or static-style `ClassName.method(args)`)
/// into a `HirExprKind::Call`, resolving the overload and stamping the
/// `HirCallTarget` codegen dispatches on.
pub(crate) fn method_call(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    method: &str,
    method_span: Span,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // Static access via `.` on a bare-identifier receiver. SIMD vector
    // builtins keep the dot form (`f32x8.splat(0.0)`) — they are
    // type-constructor builtins, not class statics. Every other static
    // receiver (class / builtin class / `Shared` / `Weak`) must use `::`:
    // a `.` there is rejected with a migration hint, while an instance
    // binding (local / param) falls through to value-receiver dispatch.
    if let ExpressionKind::Identifier(name) = &object.kind {
        if let Some(call) = vector_builtins::try_vector_method(ctx, name, method, args, span) {
            return call;
        }
        if is_static_receiver(ctx, name) {
            ctx.err(SemanticError::static_access_via_dot(name, method, span));
            ctx.walk_args_for_errors(args);
            return ctx.make_error(span, HirType::Unit);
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
    // SIMD instance-method dispatch — `v.sum()`, `v.lane(k)`,
    // `v.withLane(k, x)`, `v.fma(b, c)`, … The receiver is a `Vec`
    // value (the static `f64x4.op(v, …)` form keys off a type *name*
    // upstream). Lane ops + every operation reachable on a value;
    // producers (splat/load/literal) are rejected inside.
    if let Some(shape) = vector_builtins::vec_shape(&receiver.ty) {
        return vector_builtins::dispatch_vec_instance(ctx, receiver, shape, method, args, span);
    }
    // Primitive-receiver method dispatch — `"abc".length()` routes
    // to the `stringLength` free fn, `42.toString()` routes to
    // `i32ToString`, etc. Sits before User-class resolution so
    // primitive-typed receivers don't fall through to
    // `method_not_found`.
    // Peel a `T | null` receiver for primitive dispatch: a `?.` safe call
    // resolves the method against the payload type (the call site guards
    // the null at runtime). `peel_class_id` already peels nullable for the
    // User-class path below; this mirrors it for string / numeric. The
    // peeled type also relabels the receiver passed to the primitive
    // free-fn so its `string` / numeric parameter matches (the value is
    // the same pointer / scalar — `Nullable<String>` is an opaque ptr).
    let peeled_ty = match &receiver.ty {
        HirType::Nullable(inner) => (**inner).clone(),
        other => other.clone(),
    };
    let is_string_receiver = matches!(peeled_ty, HirType::String);
    let is_numeric_receiver = matches!(
        peeled_ty,
        HirType::I32 | HirType::I64 | HirType::F64 | HirType::Bool
    );
    if is_string_receiver || is_numeric_receiver {
        let recv_ty = peeled_ty.clone();
        let mut prim_recv = receiver;
        prim_recv.ty = peeled_ty;
        let extra: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
        // A trait `impl Self` method on this primitive receiver (the bounds
        // path: `key.hashCode()` with `key : i32`) resolves to a static
        // call to the lowered impl-Self function. Checked before the
        // built-in primitive table so a user-declared trait method wins.
        if let Some(call) =
            super::trait_fallback::try_impl_self_method(ctx, &prim_recv, method, &extra, span)
        {
            return call;
        }
        let result = if is_string_receiver {
            primitives::try_string_method(ctx, prim_recv, method, method_span, extra, span)
        } else {
            primitives::try_numeric_method(ctx, prim_recv, method, method_span, extra, span)
        };
        if let Some(call) = result {
            return call;
        }
        // Hitting this path means the method isn't in the primitive
        // table; emit the regular method-not-found diagnostic. The args
        // were already converted into `extra` above (which visited each
        // for nested errors and minted their NodeIds) — re-walking them
        // here would double every nested-arg diagnostic and inflate the
        // NodeId counter, so `extra` is simply dropped, not re-converted.
        let recv_ty_str = ctx.pretty_type(&recv_ty);
        ctx.err(SemanticError::method_not_found(&recv_ty_str, method, span));
        return ctx.make_error(span, HirType::Unit);
    }
    // Generic type-parameter receiver: `this.v.mark()` where `v : T` and the
    // enclosing class bounds `T : Marker`. Resolve against the bound trait's
    // contract so the template type-checks (a concrete instantiation later
    // dispatches to the type argument's method).
    if let HirType::TypeParam(idx) = receiver.ty {
        if let Some(call) = super::trait_fallback::try_bound_param_method(
            ctx,
            idx as usize,
            &receiver,
            method,
            method_span,
            args,
            span,
        ) {
            return call;
        }
    }
    // Trait-typed receiver: `r.read()` where `r : Reader`. The
    // method is resolved against the trait contract (not a class
    // method table), and the call lowers to a RTTI-backed
    // `HirCallTarget::TraitMethod`. Sits before the class path
    // because the trait id peels through `peel_class_id` too, but
    // its `method_overloads` table is empty — falling through would
    // mis-diagnose a contract method as `method_not_found`.
    if let Some(iface_id) = receiver.ty.peel_class_id() {
        // Bounds-safe lookup: `peel_class_id` can yield an id not in the
        // table for a malformed / minimal program (a direct `type_def`
        // would panic).
        if matches!(
            ctx.program.types.get(iface_id.0 as usize).map(|(_, d)| d),
            Some(axle_hir::HirTypeDef::Trait { .. })
        ) {
            return super::trait_dispatch::trait_method_call(
                ctx,
                receiver,
                iface_id,
                method,
                method_span,
                args,
                span,
            );
        }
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
    // The concrete receiver's class id — the instantiation that carries
    // the call-site `type_args`. This, not the *defining* class returned
    // by resolution, drives the generic substitution below: a method
    // inherited from a base is declared on the base (`class`) but the
    // `type_args` to substitute belong to the receiver's instantiation.
    let receiver_class_id = receiver.ty.peel_class_id();
    let resolution = receiver_class_id.and_then(|id| {
        resolve_overload(ctx, id, method, id, &user_hir_args)
            .or_else(|| resolve_method(ctx, id, method))
    });
    // The shared tail prepends the value receiver as `self` for an instance
    // method, or drops it for a static one (rare on a value receiver — the
    // user wrote `value.staticMethod()`).
    match resolution {
        Some(resolved) => finish_method_call(
            ctx,
            resolved,
            ReceiverSource::Value(receiver),
            receiver_class_id,
            user_hir_args,
            span,
            method_span,
        ),
        None => {
            // No class method resolved — fall back to a trait default body
            // grafted onto the class (the class omitted a defaulted method).
            // The grafted free function expects `[receiver, ...user args]`.
            let recv_ty_for_err = receiver.ty.clone();
            let prelim_args: Vec<HirExpr> =
                std::iter::once(receiver).chain(user_hir_args).collect();
            if let Some(call) = super::trait_fallback::try_trait_default_method(
                ctx,
                receiver_class_id,
                method,
                prelim_args,
                span,
            ) {
                return call;
            }
            let recv_ty = ctx.pretty_type(&recv_ty_for_err);
            ctx.err(SemanticError::method_not_found(&recv_ty, method, span));
            // The args were already converted into `user_hir_args` above
            // (each visited for nested errors, its NodeId minted) and
            // consumed by the trait-default attempt. Re-walking `args` here
            // would re-lower the same AST, doubling every nested-arg
            // diagnostic and inflating the NodeId counter — so nothing is
            // re-converted.
            ctx.make_error(span, HirType::Unit)
        }
    }
}

/// `true` when `name` is a static receiver whose members must be reached
/// with `::` — a class / enum type, a builtin class (`Console`, …), or
/// the `Shared` / `Weak` ownership intrinsics. SIMD vector type names are
/// deliberately excluded: they keep the dot form. An instance binding
/// (local / param) is not a static receiver, so it falls through to
/// value-receiver dispatch.
fn is_static_receiver(ctx: &LowerCtx, name: &str) -> bool {
    name == "Shared"
        || name == "Weak"
        || ctx.stdlib_meta.prelude.builtin_classes.contains_key(name)
        || ctx.naming.ids.lookup_type(name).is_some()
}

/// Static-style call on a bare identifier that names a class /
/// intrinsic / builtin / vector type — `Console::println(…)`,
/// `Shared::wrap(x)`, `f32x8::splat(0.0)`, `Math::sqrt(x)`. Reached only
/// from the `::` scoped-path form (`method_call` rejects a `.` on a static
/// receiver with a migration hint). Returns `None` when `name` is not a
/// static receiver so the caller can fall through to value-receiver
/// dispatch.
pub(crate) fn static_identifier_call(
    ctx: &mut LowerCtx,
    name: &str,
    method: &str,
    method_span: Span,
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    // `Shared::wrap(x)` / `Shared::try_unwrap(s)` are compiler intrinsics
    // that move ownership across the `own ↔ Shared<T>` boundary. They
    // lower to dedicated HIR variants — codegen turns them into
    // `axle_shared_alloc` + memcpy + `libc::free` (wrap) and speculative
    // `axle_refcount_decrement` + diamond (try_unwrap).
    if name == "Shared" {
        if let Some(call) = shared_call::shared_transition_call(ctx, method, args, span) {
            return Some(call);
        }
    }
    // `Weak::upgrade(w)` — recover a `Shared<T>` if the payload is still
    // alive (`axle_weak_upgrade`), mirroring the `Shared::*` intrinsics.
    if name == "Weak" {
        if let Some(call) = weak_call::weak_transition_call(ctx, method, args, span) {
            return Some(call);
        }
    }
    // SIMD vector receiver: `f32x8::splat(0.0)`, `i32x4::fma(...)` etc.
    // Detected by name shape and dispatched to a dedicated module that
    // emits HirCallTarget::VectorBuiltin (per-op arity/type checks).
    if let Some(call) = vector_builtins::try_vector_method(ctx, name, method, args, span) {
        return Some(call);
    }
    // Builtin classes (`Console`, `System`, …): a matching `__`-prefixed
    // `BuiltinId` routes through codegen's typed-variadic dispatch instead
    // of per-overload FFI symbols.
    if ctx.stdlib_meta.prelude.builtin_classes.contains_key(name) {
        if let Some(id) = axle_hir::builtins::id_for_method(method) {
            ctx.note_builtin_usage(id);
            let hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
            // Same arity/type guard the free-function path applies to a
            // `HirCallTarget::Builtin` — a builtin reached via a builtin
            // class (`Console::println(…)`) must not escape the check the
            // bare-call form runs. A no-op for the variadic `__print` /
            // `__println` entries; uniform for any future non-variadic
            // builtin made addressable this way.
            super::signature::check_builtin_signature(ctx, id, &hir_args, span);
            // Type the call by the builtin's real return shape — a flat
            // `Unit` corrupts typechecks on value-returning builtins.
            let ret_ty = axle_hir::builtins::return_type_for(id).unwrap_or(HirType::Unit);
            return Some(ctx.make_call(
                span,
                ret_ty,
                HirCallTarget::Builtin(id),
                hir_args,
                method_span,
            ));
        }
    }
    // A user class (`Math`, `Path`, `F64`, …): resolve `method` on its
    // table via the static-method path.
    if let Some(class_id) = ctx.naming.ids.lookup_type(name) {
        return Some(static_method_call(
            ctx,
            class_id,
            method,
            method_span,
            args,
            span,
        ));
    }
    None
}

/// `ClassName::method(args)` — static-style dispatch. A resolved
/// `static fn` takes the user args verbatim; an instance method desugars
/// to `(new ClassName()).method(args)`, where a fresh zero-arg allocation
/// drives the receiver and the regular method dispatch handles the rest.
/// Allocation is cheap (an i32 handle) and the underlying class methods
/// (e.g. `Console`) ignore the handle since they act on process-wide
/// stdio state.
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
    match resolution {
        // A `static fn` takes the user args verbatim; an instance method
        // desugars to `(new ClassName()).method(args)` — the shared tail
        // synthesises the allocation only when the resolved method is an
        // instance method.
        Some(resolved) => finish_method_call(
            ctx,
            resolved,
            ReceiverSource::SynthAlloc(class_id),
            Some(class_id),
            user_hir_args,
            span,
            method_span,
        ),
        None => {
            let recv_ty = ctx.pretty_type(&HirType::User(class_id));
            ctx.err(SemanticError::method_not_found(&recv_ty, method, span));
            // The args were already lowered into `user_hir_args` above (each
            // visited for nested errors, its NodeId minted). Re-walking `args`
            // here would re-lower the same AST, doubling every nested-arg
            // diagnostic and inflating the NodeId counter — so nothing is
            // re-converted; `user_hir_args` is simply dropped.
            ctx.make_error(span, HirType::Unit)
        }
    }
}

/// Where the receiver value for a resolved method call comes from — the one
/// axis on which the instance (`obj.method()`) and static-style
/// (`ClassName::method()`) call tails differ. Everything downstream of
/// resolution is identical and lives in [`finish_method_call`].
enum ReceiverSource {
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
/// is a no-op — so unifying the tails gives the static path the substitution
/// it previously lacked.
fn finish_method_call(
    ctx: &mut LowerCtx,
    resolved: (TypeId, MethodId, FunctionId),
    receiver: ReceiverSource,
    receiver_class_id: Option<TypeId>,
    user_hir_args: Vec<HirExpr>,
    span: Span,
    method_span: Span,
) -> HirExpr {
    let (class, method_id, fn_id) = resolved;
    let is_static = ctx
        .program
        .functions
        .get(fn_id.0 as usize)
        .map(|f| f.kind.is_static_method())
        .unwrap_or(false);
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
                    ty: cid,
                    args: Vec::new(),
                    strategy: axle_hir::HirAllocStrategy::default(),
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
