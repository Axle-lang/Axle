//! `obj.method(args)` — a callee hung off a receiver.
//!
//! The tail both call shapes share, once the callee is resolved, lives in
//! [`finish`]. The two static-vs-instance axes are [`static_call`] (the
//! `ClassName::method(args)` half) and [`struct_receiver`] (a value receiver
//! promoted to the pointer `self` the callee takes); [`shared_receiver`] is
//! the `Shared<T>` handle reached through to its payload, and [`safe_nav`] is
//! the `?.` guard [`safe_method`] desugars through. [`declared_call`] is the
//! call the compiler writes itself, on a method a class is expected to declare.
//!
//! Once a branch has converted its arguments it must not convert them again:
//! re-walking the same AST doubles every nested-arg diagnostic and inflates the
//! node-id counter, so a `Vec<HirExpr>` a branch drops is dropped, not
//! re-lowered.

pub(crate) mod declared_call;
mod finish;
mod safe_method;
pub(crate) mod safe_nav;
pub(crate) mod shared_receiver;
pub(crate) mod static_call;
pub(crate) mod struct_receiver;

use std::iter;

pub(super) use finish::{finish_method_call, MethodCallSite, ReceiverSource};
pub(crate) use safe_method::safe_method_call;

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::tables::primitive_methods;
use axle_hir_core::ty::HirType;

use axle_ast::declaration::TRAIT_PATH_SEP;
use axle_ast::expression::{Expression as AstExpression, ExpressionKind};
use axle_hir::expr::{HirArraySegment, HirCallTarget, HirExpr, HirExprKind, HirFieldExpr};
use axle_hir::program::HirTypeDef;

use super::CalledMethod;
use super::{named_args, trait_dispatch, trait_fallback};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::resolution::{
    resolve_method, resolve_overload, ResolvedMethod,
};
use crate::hir_builder::expr::dispatch::calls::signature::check_indirect_signature;
use crate::hir_builder::expr::dispatch::calls::static_call::is_static_receiver;
use crate::hir_builder::expr::dispatch::calls::{
    arg_slots, primitives, task_methods, vector_builtins,
};
use crate::hir_builder::expr::mem::array_concat;
use crate::hir_builder::expr::{access, convert_expression, primitive_members};
use crate::hir_builder::null_scope;

/// Lower `obj.method(args)` (or static-style `ClassName.method(args)`) into a
/// [`HirExprKind::Call`], resolving the overload and stamping the
/// [`HirCallTarget`] codegen dispatches on.
///
/// The receiver is tried against each dispatch in turn and the first that
/// applies returns: a static receiver, a failed or a nullable one, then the
/// receivers that have no class (an array's `concat`, a `Future`, a SIMD
/// vector, a primitive, a type parameter, a trait object), and last the class
/// method table with its fallbacks. Each step says why it sits where it does.
///
/// The arguments are converted once: a branch that drops them does not lower
/// them again (see the module docs). Labels are split on the class path only,
/// and checked by [`finish_method_call`].
pub(crate) fn method_call(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    call: CalledMethod<'_>,
) -> HirExpr {
    let CalledMethod {
        method,
        method_span,
        args,
        span,
    } = call;

    // `i8::from(x)`: the head is a type, so the member is looked up on the type
    // and no receiver is lowered.
    if let ExpressionKind::PrimitiveType(name) = &object.kind {
        return primitive_members::call(ctx, *name, method, args, span);
    }

    // A `.` on a bare-identifier receiver is static access only via a SIMD
    // vector builtin (`f32x8::splat`); every other static receiver needs `::`,
    // while a local / param instance binding falls through to value dispatch.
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

    // A receiver whose own lowering already failed carries the poisoned type.
    // Dispatching on it would report a second fault — "method not found on
    // `<type error>`" — about a type no source wrote, which buries the
    // diagnostic that actually explains the program.
    if matches!(receiver.ty, HirType::Error) {
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Error);
    }

    // Strict null discipline — the method-call half of what
    // `access::field_access` applies to a field read. Every dispatch below
    // reaches through the receiver, so it is asked once here, above the
    // branches — asked per branch it would cover one dispatch kind only — and
    // `?.` needs no exemption.
    if matches!(receiver.ty, HirType::Nullable(_))
        && !null_scope::receiver_is_proven_non_null(&receiver, ctx)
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
        && array_concat::array_source_elem(&receiver.ty).is_some()
        && args.len() == 1
    {
        let other = convert_expression(ctx, &args[0]);
        return array_concat::build_array_concat(
            ctx,
            vec![
                HirArraySegment::Spread(receiver),
                HirArraySegment::Spread(other),
            ],
            span,
        );
    }

    // Before the primitive and User-class paths: a `Future<T>` has no class.
    if matches!(receiver.ty, HirType::Future(_)) {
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

    // Primitive-receiver dispatch — `"abc".equals(x)` routes to `stringEquals`,
    // `42.toString()` to `i32ToString` — before User-class resolution so a
    // primitive receiver never falls through to `method_not_found`.
    // A `T | null` receiver is peeled for this dispatch: a `?.` safe call
    // resolves against the payload type, and the peeled type relabels the
    // free-fn receiver so its `string` / numeric parameter matches (same
    // pointer — `Nullable<String>` is an opaque ptr).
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

        // An impl-block method on this primitive receiver (the bounds path:
        // `key.hashCode()` with `key : i32`) resolves to a static call to the
        // lowered body. Checked before the built-in primitive table so a
        // user-declared trait method wins.
        if let Some(call) = trait_fallback::try_impl_method(ctx, &prim_recv, method, &extra, span) {
            return call;
        }
        let call = primitives::PrimitiveMethodCall {
            receiver: prim_recv,
            method,
            method_span,
            extra_args: extra,
            span,
        };
        let result = if is_string_receiver {
            primitives::try_string_method(ctx, call)
        } else {
            primitives::try_numeric_method(ctx, call)
        };
        if let Some(call) = result {
            return call;
        }

        // Not in the primitive table: emit `method_not_found`. `extra` was
        // already converted and is dropped, not re-converted (see the module
        // docs).
        let recv_ty_str = ctx.pretty_type(&recv_ty);
        ctx.err(SemanticError::method_not_found(&recv_ty_str, method, span));
        return ctx.make_error(span, HirType::Unit);
    }

    // Generic type-parameter receiver: `self.v.mark()` where `v : T` and the
    // enclosing class bounds `T : Marker`. Resolve against the bound trait's
    // contract so the template type-checks (a concrete instantiation later
    // dispatches to the type argument's method).
    if let HirType::TypeParam(idx) = receiver.ty {
        if let Some(call) = trait_fallback::try_bound_param_method(
            ctx,
            idx as usize,
            &receiver,
            CalledMethod {
                method,
                method_span,
                args,
                span,
            },
        ) {
            return call;
        }
    }

    // Trait-typed receiver: the method resolves against the trait contract,
    // not a class method table, lowering to a RTTI-backed
    // `HirCallTarget::TraitMethod`. Sits before the class path, whose empty
    // `method_overloads` would mis-diagnose a contract method as not found.
    if let Some(iface_id) = receiver.ty.peel_class_id() {
        // Bounds-safe lookup: `peel_class_id` can yield an id not in the
        // table for a malformed / minimal program (a direct `type_def`
        // would panic).
        if matches!(
            ctx.program.types.get(iface_id.0 as usize).map(|(_, d)| d),
            Some(HirTypeDef::Trait { .. })
        ) {
            return trait_dispatch::trait_method_call(
                ctx,
                receiver,
                iface_id,
                CalledMethod {
                    method,
                    method_span,
                    args,
                    span,
                },
            );
        }
    }

    // Peel the receiver to a concrete `User(TypeId)` to look up its method
    // table; a class that didn't declare the method walks its `extends`
    // chain, so `derived.handle()` reaches `Base::handle`.
    //
    // Labels come off here, the last point before the args are lowered, and
    // are checked in `finish_method_call`; every earlier branch returns
    // without splitting, so a label on those forms keeps its wrapper (E0745).
    let named = named_args::split(args);
    let (args, labels) = match &named {
        Some((values, labels)) => (values.as_slice(), labels.as_slice()),
        None => (args, &[][..]),
    };
    let user_hir_args =
        arg_slots::convert_method_args(ctx, receiver.ty.peel_class_id(), method, args);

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
    let resolution = match (resolution, receiver_class_id) {
        (None, Some(id)) => match trait_qualified_member(ctx, id, method, &user_hir_args, span) {
            Ok(found) => found,
            Err(refused) => return *refused,
        },
        (found, _) => found,
    };

    // The shared tail prepends the value receiver as `self` for an instance
    // method, or drops it for a static one (rare on a value receiver — the
    // user wrote `value.staticMethod()`).
    match resolution {
        Some(resolved) => finish_method_call(
            ctx,
            MethodCallSite {
                resolved,
                method_name: method,
                receiver: ReceiverSource::Value(receiver),
                receiver_class_id,
                user_hir_args,
                labels,
                span,
                method_span,
            },
        ),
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

            // No class method resolved — an impl block may still supply the
            // body for a value receiver (a box-compatible struct / enum).
            if let Some(call) =
                trait_fallback::try_impl_method(ctx, &receiver, method, &user_hir_args, span)
            {
                return call;
            }

            // No class method resolved — fall back to a trait default body
            // grafted onto the class (the class omitted a defaulted method).
            // The grafted free function expects `[receiver, ...user args]`.
            let recv_ty_for_err = receiver.ty.clone();
            let prelim_args: Vec<HirExpr> = iter::once(receiver).chain(user_hir_args).collect();
            if let Some(call) = trait_fallback::try_trait_default_method(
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

            // `user_hir_args` was already converted and consumed by the
            // trait-default attempt; dropped, not re-converted (see the module
            // docs).
            ctx.make_error(span, HirType::Unit)
        }
    }
}

/// Lower `obj.field(args)` where `field` is a function-typed field of the
/// receiver's class — a callback stored on the object. Reads the field off the
/// receiver and calls the resulting function value indirectly, checking the
/// arguments against the field's stamped `FunctionSig`. Returns `None` when the
/// receiver has no concrete class, no such field, or a non-function field.
/// A bare `recv.method()` the class answers only through members that name a
/// trait (`fn Shape::v`): one such member is the call's body; two leave the
/// call naming neither, refused (E0785) with the qualified call
/// `Trait::method(value)` as the way to say which. Inside a trait's default
/// body, that trait's member is the one meant.
fn trait_qualified_member(
    ctx: &mut LowerCtx,
    class: TypeId,
    method: &str,
    user_args: &[HirExpr],
    span: Span,
) -> Result<Option<ResolvedMethod>, Box<HirExpr>> {
    let mut keys = ctx.program.trait_qualified_members(class, method);
    if let Some(serving) = ctx.fn_ctx.serving_trait {
        let of_serving: Vec<String> = keys
            .iter()
            .filter(|key| {
                key.rsplit_once(TRAIT_PATH_SEP)
                    .is_some_and(|(path, _)| ctx.program.path_names_trait(path, serving))
            })
            .cloned()
            .collect();
        if of_serving.len() == 1 {
            keys = of_serving;
        }
    }
    match keys.as_slice() {
        [] => Ok(None),
        [key] => Ok(resolve_overload(ctx, class, key, class, user_args)
            .or_else(|| resolve_method(ctx, class, key))),
        [first, second, ..] => {
            let target = ctx.program.type_def(class).name().to_string();
            let trait_of = |key: &str| {
                key.rsplit_once(TRAIT_PATH_SEP)
                    .map_or(key, |(path, _)| path)
                    .to_string()
            };
            ctx.err(SemanticError::impl_method_ambiguous(
                &target,
                method,
                &trait_of(first),
                &trait_of(second),
                span,
            ));
            Err(Box::new(ctx.make_error(span, HirType::Error)))
        }
    }
}

fn fn_field_call(
    ctx: &mut LowerCtx,
    receiver: &HirExpr,
    class_id: Option<TypeId>,
    field: &str,
    mut args: Vec<HirExpr>,
    span: Span,
) -> Option<HirExpr> {
    let id = class_id?;
    let (index, field_ty) = access::lookup_field(ctx, id, field, span)?;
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
