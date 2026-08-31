//! `obj.method(args)` — instance + static method-call lowering and
//! overload resolution. The tail both shapes share, once the callee is
//! resolved, lives in [`finish`].

mod finish;

pub(super) use finish::{finish_method_call, MethodCallSite, ReceiverSource};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_diagnostics::Span;
use axle_hir::{
    primitive_methods, HirCallTarget, HirExpr, HirExprKind, HirFieldExpr, HirType, TypeId,
};

use crate::hir_builder::expr::dispatch::calls::resolution::{resolve_method, resolve_overload};
use crate::hir_builder::expr::dispatch::calls::signature::check_indirect_signature;
use crate::hir_builder::expr::dispatch::calls::static_call::is_static_receiver;
use crate::hir_builder::expr::dispatch::calls::{
    lambda_args, primitives, task_methods, vector_builtins,
};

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
    // Strict null discipline, the method-call half of the rule
    // `access::field_access` applies to a field read. Every dispatch below
    // reaches through the receiver — a class method loads the object, a trait
    // method loads its `__type_id` tag, a primitive shim takes the value — so
    // a receiver not proven non-null in this frame is a fault at runtime,
    // whichever branch claims it.
    //
    // It has to be asked here, once, before dispatch. Asking inside a branch
    // would answer only for that branch: the class path happens to be caught
    // downstream by the `self` parameter slot in `check_call_signature_subst`,
    // and the trait path has no slot to be caught by, so the same program was
    // rejected on a concrete receiver and lowered to a null tag load on a
    // trait-typed one.
    //
    // `?.` reaches this function through `safe_method::safe_method_call`,
    // whose guard binds the receiver to a temp declared with the **peeled**
    // type — inside the else-branch the value is proven non-null — so the
    // safe form passes here without an exemption to carry.
    if matches!(receiver.ty, HirType::Nullable(_))
        && !crate::hir_builder::null_scope::receiver_is_proven_non_null(&receiver, ctx)
    {
        let pretty = ctx.pretty_type(&receiver.ty);
        ctx.err(SemanticError::method_on_nullable_receiver(
            method,
            &pretty,
            method_span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    }
    // `arr.concat(other)` on an array receiver — pure sugar for
    // `[ ...arr, ...other ]` / `arr + other`, routed through the single
    // concat lowering. Sits before the primitive / class paths so an
    // array's `.concat` never falls through to `method_not_found`.
    if method == "concat"
        && crate::hir_builder::expr::mem::array_concat::array_source_elem(&receiver.ty).is_some()
        && args.len() == 1
    {
        let other = convert_expression(ctx, &args[0]);
        return crate::hir_builder::expr::mem::array_concat::build_array_concat(
            ctx,
            vec![
                axle_hir::HirArraySegment::Spread(receiver),
                axle_hir::HirArraySegment::Spread(other),
            ],
            span,
        );
    }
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
    // Primitive-receiver method dispatch — `"abc".equals(x)` routes
    // to the `stringEquals` free fn, `42.toString()` routes to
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
    // Whether a receiver is offered to the primitive surface is the tables'
    // own question, asked one step before "what does it offer", so both this
    // dispatcher and the LSP's completion read the same answer.
    let is_string_receiver = matches!(peeled_ty, HirType::String);
    if primitive_methods::admits_receiver(&peeled_ty) {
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
    // Generic type-parameter receiver: `self.v.mark()` where `v : T` and the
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
    // look up the method table for that class. Anything without a
    // concrete class id — a primitive, array, lambda, unknown — yields
    // `None` here and flows to the resolution's `None` arm below, which
    // surfaces `method_not_found` with the receiver's source span.
    // Look up the method on the receiver's concrete class, then
    // walk the `extends` chain if the class didn't declare it
    // locally — so `derived.handle()` calls `Base::handle` when
    // the derived class inherits without overriding.
    // Labels come off here, at the last point before the arguments are
    // lowered, and are checked in `finish_method_call` once overload
    // resolution has named the callee. Every earlier branch of this function
    // returns without splitting, so a label written on one of those forms
    // keeps its wrapper and is refused (E0745) rather than ignored.
    let named = super::named_args::split(args);
    let (args, labels) = match &named {
        Some((values, labels)) => (values.as_slice(), labels.as_slice()),
        None => (args, &[][..]),
    };
    let user_hir_args =
        lambda_args::convert_method_args(ctx, receiver.ty.peel_class_id(), method, args);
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
        Some(resolved) => {
            check_private_method_access(ctx, method, resolved.0, method_span);
            finish_method_call(
                ctx,
                MethodCallSite {
                    resolved,
                    receiver: ReceiverSource::Value(receiver),
                    receiver_class_id,
                    user_hir_args,
                    labels,
                    span,
                    method_span,
                },
            )
        }
        None => {
            // A function-typed field invoked as a method (`obj.cb(args)` — a
            // callback stored on the object): resolve `method` as a field,
            // read it, and call the resulting function value indirectly.
            // Checked before the trait-default fallback since a field named
            // `method` cannot also name a method on the same class.
            if let Some(call) = fn_field_call(
                ctx,
                &receiver,
                receiver_class_id,
                method,
                user_hir_args.clone(),
                span,
            ) {
                return call;
            }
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

/// Lower `obj.field(args)` where `field` is a function-typed field of the
/// receiver's class — a callback stored on the object. Reads the field off the
/// receiver and calls the resulting function value indirectly, checking the
/// arguments against the field's stamped `FunctionSig`. Returns `None` when the
/// receiver has no concrete class, no such field, or a non-function field.
fn fn_field_call(
    ctx: &mut LowerCtx,
    receiver: &HirExpr,
    class_id: Option<TypeId>,
    field: &str,
    mut args: Vec<HirExpr>,
    span: Span,
) -> Option<HirExpr> {
    let id = class_id?;
    let (index, field_ty) = crate::hir_builder::expr::access::lookup_field(ctx, id, field, span)?;
    let HirType::Function(sig) = field_ty.clone() else {
        return None;
    };
    let field_read = ctx.make_expr(
        span,
        field_ty,
        HirExprKind::Field(HirFieldExpr::new(Box::new(receiver.clone()), index, id)),
    );
    check_indirect_signature(ctx, &sig, &mut args, span);
    let ret = (*sig.return_type).clone();
    Some(ctx.make_call(
        span,
        ret,
        HirCallTarget::Indirect(Box::new(field_read)),
        args,
        span,
    ))
}

/// Reject a call to a private (`__`-prefixed) method from outside its defining
/// class. A `__` method is an internal implementation helper that may break the
/// class's invariants (`HashMap.__rehashInto(0)` would set `cap = 0`), so it is
/// callable only from within that class. Same-class-only — a subclass or a free
/// function is rejected — so every call site of a `__` method is lexically
/// inside the class and seen together, which is what lets a bounds analysis
/// trust the class invariants the method maintains. Emits the diagnostic and
/// returns; the call is still built for error recovery.
pub(super) fn check_private_method_access(
    ctx: &mut LowerCtx,
    method: &str,
    defining_class: TypeId,
    span: Span,
) {
    if !axle_hir::naming::is_internal(method) || ctx.fn_ctx.current_class == Some(defining_class) {
        return;
    }
    let class = ctx.pretty_type(&HirType::User(defining_class));
    ctx.err(SemanticError::private_method_call(method, &class, span));
}
