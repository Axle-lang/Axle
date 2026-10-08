//! `ClassName::method(args)` — static-style method-call lowering.
//!
//! The `::` scoped-path form on a receiver that names a class / intrinsic /
//! builtin / vector type, split from the instance path (`method.rs`). Both
//! share the resolution tail [`finish_method_call`] and its
//! [`ReceiverSource`] axis — the one place static and instance dispatch
//! differ — so the shared code stays in `method.rs` and this module only owns
//! the static-receiver detection and desugar.

use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::naming::{ASYNC_RECEIVER_NAME, SHARED_TYPE_NAME, WEAK_TYPE_NAME};
use axle_hir::{builtins, HirCallTarget, HirExpr, HirType, HirTypeDef, TypeId};

use super::named_args;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::method::{
    finish_method_call, MethodCallSite, ReceiverSource,
};
use crate::hir_builder::expr::dispatch::calls::resolution::{resolve_method, resolve_overload};
use crate::hir_builder::expr::dispatch::calls::signature::check_builtin_signature;
use crate::hir_builder::expr::dispatch::calls::{
    async_call, shared_call, thread_call, vector_builtins, weak_call,
};
use crate::hir_builder::expr::dispatch::concurrency::is_stdlib_thread;

/// True when a bare identifier names a static receiver — a stdlib handle
/// wrapper (`Shared` / `Weak`), a builtin class, or any declared type. A bare
/// value binding (local / param) is not, so it falls through to value-receiver
/// dispatch.
pub(crate) fn is_static_receiver(ctx: &LowerCtx, name: &str) -> bool {
    name == SHARED_TYPE_NAME
        || name == WEAK_TYPE_NAME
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
    if name == SHARED_TYPE_NAME {
        if let Some(call) = shared_call::shared_transition_call(ctx, method, args, span) {
            return Some(call);
        }
    }
    // `Weak::upgrade(w)` — recover a `Shared<T>` if the payload is still
    // alive (`axle_weak_upgrade`), mirroring the `Shared::*` intrinsics.
    if name == WEAK_TYPE_NAME {
        if let Some(call) = weak_call::weak_transition_call(ctx, method, args, span) {
            return Some(call);
        }
    }
    // `Async::all(futures)` — the storable join mint. `Async::sleep(ms)` is
    // a genuine native (falls through to the ordinary static-method path
    // below via the user class table); only `all` is intercepted here.
    if name == ASYNC_RECEIVER_NAME {
        if let Some(call) = async_call::async_call(ctx, method, args, span) {
            return Some(call);
        }
    }
    // The OS-thread launches, asked of the resolved class so a program's own
    // `Thread` stays ordinary; only the statics are intercepted.
    let stdlib_thread = ctx
        .naming
        .ids
        .lookup_type(name)
        .filter(|id| is_stdlib_thread(ctx, *id));
    if let Some(thread_class) = stdlib_thread {
        if let Some(call) = thread_call::thread_run_call(ctx, thread_class, method, args, span) {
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
        if let Some(id) = builtins::id_for_method(method) {
            let hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
            // Same arity/type guard the free-function path applies to a
            // `HirCallTarget::Builtin` — a builtin reached via a builtin
            // class (`Console::println(…)`) must not escape the check the
            // bare-call form runs. A no-op for the variadic `__print` /
            // `__println` entries; uniform for any future non-variadic
            // builtin made addressable this way.
            check_builtin_signature(ctx, id, &hir_args, span);
            // Type the call by the builtin's real return shape — a flat
            // `Unit` corrupts typechecks on value-returning builtins.
            let ret_ty = builtins::return_type_for(id).unwrap_or(HirType::Unit);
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

/// The type parameters `class_id` declares when it is a template that was
/// given no arguments, and `None` for anything else — an ordinary class, an
/// instantiation (which carries `type_args`), a struct, an enum.
fn uninstantiated_type_params(ctx: &LowerCtx, class_id: TypeId) -> Option<String> {
    let HirTypeDef::Class {
        type_params,
        type_args,
        ..
    } = ctx.program.type_def(class_id)
    else {
        return None;
    };
    if type_params.is_empty() || !type_args.is_empty() {
        return None;
    }
    Some(type_params.join(", "))
}

/// `ClassName::method(args)` — static-style dispatch. A resolved
/// `static fn` takes the user args verbatim; an instance method desugars
/// to `(new ClassName()).method(args)`, where a fresh zero-arg allocation
/// drives the receiver and the regular method dispatch handles the rest.
/// Allocation is cheap (a registry handle) and the underlying class methods
/// (e.g. `Console`) ignore the handle since they act on process-wide
/// stdio state.
pub(crate) fn static_method_call(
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
    // Labels come off before lowering and are checked in `finish_method_call`,
    // once overload resolution has named the callee.
    let named = named_args::split(args);
    let (args, labels) = match &named {
        Some((values, labels)) => (values.as_slice(), labels.as_slice()),
        None => (args, &[][..]),
    };
    let user_hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();

    // A template's own methods are never emitted — only an instantiation's
    // are — so a call that named the template would reach codegen as a call
    // to a bodiless symbol, and LLVM's verifier would refuse the module with
    // no span to point at. Refused here, where the type arguments are the
    // thing that is missing.
    if let Some(params) = uninstantiated_type_params(ctx, class_id) {
        ctx.err(SemanticError::static_call_on_generic_template(
            &ctx.pretty_type(&HirType::User(class_id)),
            method,
            &params,
            span,
        ));
        // Poisoned rather than `Unit`: the call's own answer is unknown, and
        // a `Unit` would make every use of it a second diagnostic about a
        // type this refusal invented.
        return ctx.make_error(span, HirType::Error);
    }

    let resolution = resolve_overload(ctx, class_id, method, class_id, &user_hir_args)
        .or_else(|| resolve_method(ctx, class_id, method));
    match resolution {
        // A `static fn` takes the user args verbatim; an instance method
        // desugars to `(new ClassName()).method(args)` — the shared tail
        // synthesises the allocation only when the resolved method is an
        // instance method.
        Some(resolved) => finish_method_call(
            ctx,
            MethodCallSite {
                resolved,
                method_name: method,
                receiver: ReceiverSource::SynthAlloc(class_id),
                receiver_class_id: Some(class_id),
                user_hir_args,
                labels,
                span,
                method_span,
            },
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
