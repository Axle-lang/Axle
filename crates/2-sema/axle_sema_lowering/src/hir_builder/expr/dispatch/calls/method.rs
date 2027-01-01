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
use axle_hir_core::positions::TypeParamIndex;
use axle_hir_core::tables::primitive_methods;
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::VectorShape;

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

/// Lower `obj.method(args)` into a [`HirExprKind::Call`], resolving the overload and
/// stamping the [`HirCallTarget`] codegen dispatches on.
///
/// ```text
///  the head is a type ───────────────► its member, or a refusal
///  the receiver failed, or may be null ► refused
///  the receiver's kind ([`ReceiverKind`])
///     ├─ array, task, vector, primitive, trait object ► a surface of its own
///     └─ a type parameter, a class ───────────────────► its methods, then the fallbacks
/// ```
pub(crate) fn method_call(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    call: CalledMethod<'_>,
) -> HirExpr {
    if let Some(answer) = member_of_a_type(ctx, object, call) {
        return answer;
    }
    let receiver = convert_expression(ctx, object);
    if refuses_receiver(ctx, &receiver, call) {
        ctx.walk_args_for_errors(call.args);
        return ctx.make_error(call.span, HirType::Error);
    }

    let CalledMethod {
        method, args, span, ..
    } = call;
    match ReceiverKind::of(ctx, &receiver.ty, call) {
        ReceiverKind::Array => array_concat_call(ctx, receiver, &args[0], span),
        ReceiverKind::Task => {
            task_methods::concurrency_method_call(ctx, receiver, method, args, span)
        }
        ReceiverKind::Vector(shape) => {
            vector_builtins::dispatch_vec_instance(ctx, receiver, shape, method, args, span)
        }
        ReceiverKind::Primitive => primitive_call(ctx, receiver, call),
        ReceiverKind::Trait(contract) => {
            trait_dispatch::trait_method_call(ctx, receiver, contract, call)
        }
        ReceiverKind::TypeParam(index) => {
            trait_fallback::try_bound_param_method(ctx, index, &receiver, call)
                .unwrap_or_else(|| class_method_call(ctx, receiver, call))
        }
        ReceiverKind::Class => class_method_call(ctx, receiver, call),
    }
}

/// The call whose head names a type rather than a value; no receiver is lowered for it.
///
/// A primitive answers through its own members (`i8::from(x)`). A `.` on a class or on a
/// vector type is a static reached the wrong way: statics need `::`.
fn member_of_a_type(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    call: CalledMethod<'_>,
) -> Option<HirExpr> {
    let CalledMethod {
        method, args, span, ..
    } = call;
    if let ExpressionKind::PrimitiveType(name) = &object.kind {
        return Some(primitive_members::call(ctx, *name, method, args, span));
    }
    let ExpressionKind::Identifier(name) = &object.kind else {
        return None;
    };
    if !vector_builtins::is_vector_type_name(name) && !is_static_receiver(ctx, name) {
        return None;
    }
    ctx.err(SemanticError::static_access_via_dot(name, method, span));
    ctx.walk_args_for_errors(args);
    Some(ctx.make_error(span, HirType::Error))
}

/// Whether no method of `receiver` may be looked up: its own lowering failed, or it may
/// be null, which is reported here.
///
/// A receiver that failed, or whose type holds a part that did, is not reported
/// again: "method not found on `<type error>`" would bury the diagnostic that
/// explains the program. Null is asked once, ahead of
/// every kind of receiver, and `?.` needs no exemption: it hands over a proven payload.
fn refuses_receiver(ctx: &mut LowerCtx, receiver: &HirExpr, call: CalledMethod<'_>) -> bool {
    if receiver.ty.contains_error() {
        return true;
    }
    let may_be_null = matches!(receiver.ty, HirType::Nullable(_))
        && !null_scope::receiver_is_proven_non_null(receiver, ctx);
    if may_be_null {
        let pretty = ctx.pretty_type(&receiver.ty);
        ctx.err(SemanticError::method_on_nullable_receiver(
            call.method,
            &pretty,
            call.method_span,
        ));
    }
    may_be_null
}

/// Where the methods of a receiver are declared.
enum ReceiverKind {
    /// An array asked to `concat` another: the one method an array has.
    Array,
    /// A `Future<T>`.
    Task,
    /// A vector value, with its lanes.
    Vector(VectorShape),
    /// A number, a `bool`, a `char`, a `string`, or a proven nullable of one.
    Primitive,
    /// A value of a type parameter, answered by the traits that bound it.
    TypeParam(TypeParamIndex),
    /// A value typed by a trait, answered by its contract.
    Trait(TypeId),
    /// A value of a declared type. Whatever has no method lands here too, and is
    /// reported by the last fallback.
    Class,
}

impl ReceiverKind {
    fn of(ctx: &LowerCtx, ty: &HirType, call: CalledMethod<'_>) -> Self {
        let concatenates = call.method == "concat" && call.args.len() == 1;
        if concatenates && array_concat::array_source_elem(ty).is_some() {
            return Self::Array;
        }
        if matches!(ty, HirType::Future(_)) {
            return Self::Task;
        }
        if let Some(shape) = VectorShape::from_vec_type(ty) {
            return Self::Vector(shape);
        }
        if primitive_methods::admits_receiver(ty.peel_nullable()) {
            return Self::Primitive;
        }
        if let HirType::TypeParam(index) = ty {
            return Self::TypeParam(*index);
        }
        // The id may be absent from the table of a malformed program.
        let declared = ty
            .peel_class_id()
            .and_then(|id| Some((id, ctx.program.try_type_def(id)?)));
        match declared {
            Some((id, HirTypeDef::Trait { .. })) => Self::Trait(id),
            _ => Self::Class,
        }
    }
}

/// `arr.concat(other)`: sugar for `[...arr, ...other]`.
fn array_concat_call(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    other: &AstExpression,
    span: Span,
) -> HirExpr {
    let other = convert_expression(ctx, other);
    let segments = vec![
        HirArraySegment::Spread(receiver),
        HirArraySegment::Spread(other),
    ];
    array_concat::build_array_concat(ctx, segments, span)
}

/// `"abc".equals(x)`, `42.toString()`: a method of a primitive.
///
/// A method an impl block gives the type wins over the built-in one of the same name.
fn primitive_call(ctx: &mut LowerCtx, mut receiver: HirExpr, call: CalledMethod<'_>) -> HirExpr {
    let CalledMethod {
        method,
        method_span,
        args,
        span,
    } = call;
    // A proven nullable is the payload it holds: same bits, narrower type.
    let ty = receiver.ty.peel_nullable().clone();
    receiver.ty = ty.clone();
    let extra_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();

    if let Some(call) = trait_fallback::try_impl_method(ctx, &receiver, method, &extra_args, span) {
        return call;
    }
    let built_in = primitives::PrimitiveMethodCall {
        receiver,
        method,
        method_span,
        extra_args,
        span,
    };
    let lowered = match ty {
        HirType::String => primitives::try_string_method(ctx, built_in),
        _ => primitives::try_numeric_method(ctx, built_in),
    };
    lowered.unwrap_or_else(|| ctx.unknown_method(&ty, method, span))
}

/// A method of the receiver's class, of a base, or one of the fallbacks.
///
/// Labels come off here, the last point before the arguments are lowered, and are
/// checked in `finish_method_call`. A label on any other kind of receiver keeps its
/// wrapper (E0745).
fn class_method_call(ctx: &mut LowerCtx, receiver: HirExpr, call: CalledMethod<'_>) -> HirExpr {
    let CalledMethod {
        method,
        method_span,
        args,
        span,
    } = call;
    let named = named_args::split(args);
    let (args, labels) = match &named {
        Some((values, labels)) => (values.as_slice(), labels.as_slice()),
        None => (args, &[][..]),
    };
    // The receiver's own class, not the one that defines the method: the type arguments
    // to substitute are those of its instantiation.
    let receiver_class_id = receiver.ty.peel_class_id();
    let user_hir_args = arg_slots::convert_method_args(ctx, receiver_class_id, method, args);

    let resolution = match receiver_class_id {
        Some(class) => match resolve_in_class(ctx, class, method, &user_hir_args, span) {
            Ok(found) => found,
            Err(refused) => return *refused,
        },
        None => None,
    };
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
        None => undeclared_method_call(ctx, receiver, method, user_hir_args, span),
    }
}

/// The method `class` answers `method` with: its own overload, one it inherits, or the
/// member it declares under a trait's name.
fn resolve_in_class(
    ctx: &mut LowerCtx,
    class: TypeId,
    method: &str,
    user_args: &[HirExpr],
    span: Span,
) -> Result<Option<ResolvedMethod>, Box<HirExpr>> {
    let declared = resolve_overload(ctx, class, method, class, user_args)
        .or_else(|| resolve_method(ctx, class, method));
    match declared {
        Some(resolved) => Ok(Some(resolved)),
        None => trait_qualified_member(ctx, class, method, user_args, span),
    }
}

/// What answers a method the class does not declare: a field holding a function, the body
/// an impl block supplies, the default a trait gives. Nothing else does, and the call is
/// reported.
///
/// The field comes first: it cannot share its name with a method of the class.
fn undeclared_method_call(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    method: &str,
    user_args: Vec<HirExpr>,
    span: Span,
) -> HirExpr {
    let class = receiver.ty.peel_class_id();
    let through_field = fn_field_call(ctx, &receiver, class, method, user_args.clone(), span);
    if let Some(call) = through_field {
        return call;
    }
    if let Some(call) = trait_fallback::try_impl_method(ctx, &receiver, method, &user_args, span) {
        return call;
    }

    // The grafted default is a free function: the receiver is its first argument.
    let receiver_ty = receiver.ty.clone();
    let all_args: Vec<HirExpr> = iter::once(receiver).chain(user_args).collect();
    trait_fallback::try_trait_default_method(ctx, class, method, all_args, span)
        .unwrap_or_else(|| ctx.unknown_method(&receiver_ty, method, span))
}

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
    let found = access::lookup_field(ctx, id, field, span)?;
    let HirType::Function(sig) = found.ty.clone() else {
        return None;
    };
    let read = HirFieldExpr::of_slot(found.slot, receiver.clone());
    let field_read = ctx.make_expr(span, found.ty, HirExprKind::Field(read));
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
