//! `f(args)` — free-function call lowering.

use crate::error::SemanticError;
use crate::hir_builder::ctx::{CallableResolution, LowerCtx};
use crate::hir_builder::expr::convert_expression;
use axle_ast::{AxleType, Expression as AstExpression, ExpressionKind};
use axle_diagnostics::Span;
use axle_hir::{HirCallTarget, HirExpr, HirType};

use crate::hir_builder::expr::dispatch::calls::return_ty::{fn_return_type, resolve_return_type};
use crate::hir_builder::expr::dispatch::calls::signature::{
    check_builtin_signature, check_call_signature, check_indirect_signature, pad_optional_args,
};
use crate::hir_builder::expr::dispatch::calls::{lambda_args, unchecked_index, vector_builtins};

/// Lower `f(args)` into a `HirExprKind::Call`, routing the callee by
/// shape (bare identifier / scoped path) and stamping the resolved
/// `HirCallTarget` codegen dispatches on.
pub(crate) fn function_call(
    ctx: &mut LowerCtx,
    callee: &AstExpression,
    args: &[AstExpression],
    generic_args: &[AxleType],
    span: Span,
) -> HirExpr {
    // Route by callee shape; an unresolvable callee yields a
    // `HirExpr::Error` (not a corrupted call target) so the HIR builder
    // keeps accumulating further errors. Bare-identifier resolution
    // priority lives on `resolve_identifier_target`.
    let target = match &callee.kind {
        ExpressionKind::Identifier(name) => {
            match resolve_identifier_target(ctx, name, args, callee.span, span) {
                IdentTarget::Ready(call) => return call,
                IdentTarget::Target(target) => target,
            }
        }
        ExpressionKind::ScopedPath { namespace, name } => {
            return scoped_path_call(ctx, namespace, name, callee, args, span);
        }
        _ => {
            let _ = convert_expression(ctx, callee);
            ctx.err(SemanticError::callee_not_callable(callee.span));
            ctx.walk_args_for_errors(args);
            return ctx.make_error(span, HirType::Unit);
        }
    };
    let mut hir_args: Vec<HirExpr> = lambda_args::convert_fn_args(ctx, &target, args);
    // Pad dropped trailing optional (`b? : i32`) arguments with `null` BEFORE
    // the monomorphisation gate below, which requires the arg count to equal
    // the param count to specialise a generic callee. Without padding first, a
    // generic call that omits an optional (`pick(7)` for `fn pick<T>(a : T,
    // b? : i32)`) would skip monomorphisation and then mismatch against the raw
    // `TypeParam` params with a meaningless `T0` diagnostic.
    if let HirCallTarget::Function(fid) = &target {
        pad_optional_args(ctx, *fid, &mut hir_args, span, &[]);
    }
    // Explicit type arguments from a turbofish call `f<T>(…)`. When present
    // they pin the monomorphisation directly, so a free fn whose `T` appears
    // only in the body (uninferrable from the value args) becomes callable.
    let explicit: Vec<HirType> = generic_args
        .iter()
        .map(|t| crate::hir_builder::types::resolve_type(ctx, t, span))
        .collect();
    // Type arguments are only meaningful on a generic function; reject a
    // turbofish on a non-generic callee (`f<i32>()` where `f` has no type
    // params) rather than silently dropping the arguments.
    if !explicit.is_empty() {
        let is_generic = matches!(&target, HirCallTarget::Function(fid)
            if ctx.program.functions.get(fid.0 as usize).is_some_and(|f| !f.type_params.is_empty()));
        if !is_generic {
            let name = match &callee.kind {
                ExpressionKind::Identifier(n) => n.as_str(),
                _ => "",
            };
            ctx.err(SemanticError::type_args_on_non_generic(name, span));
            return ctx.make_error(span, HirType::Unit);
        }
    }
    // A generic free function (`fn id<T>(…)`) dispatches to a per-call
    // monomorphised copy: infer the concrete type arguments from the argument
    // types and retarget the call to the specialised function. The abstract
    // template is skipped by codegen, so the call must reach the instance.
    let target =
        match target {
            // Bounds-safe: a `fid` with no pushed `HirFunction` (a minimal /
            // malformed program) degrades to "not generic" instead of panicking.
            // Also require the arg count to match the param count: on an arity
            // mismatch, fall through to `check_call_signature` so the call surfaces
            // the truer `E0006 wrong number of arguments` rather than a spurious
            // "cannot infer type argument" from zipping too-few args.
            HirCallTarget::Function(fid)
                if ctx.program.functions.get(fid.0 as usize).is_some_and(|f| {
                    !f.type_params.is_empty() && f.params.len() == hir_args.len()
                }) =>
            {
                match crate::hir_builder::stdlib_class::monomorphise_free_fn_call(
                    ctx,
                    fid,
                    &hir_args,
                    (!explicit.is_empty()).then_some(explicit.as_slice()),
                    span,
                ) {
                    Some(specialised) => HirCallTarget::Function(specialised),
                    None => return ctx.make_error(span, HirType::Unit),
                }
            }
            other => other,
        };
    // Arity + arg-type checks so callers with the wrong shape surface
    // E0006 / E0001 here rather than blowing up in codegen.
    // `check_call_signature` may also rewrite individual args with an
    // implicit-widening `Cast` so codegen sees the right LLVM type.
    match &target {
        HirCallTarget::Function(fid) => {
            // Already padded above (before the monomorphisation gate); a
            // second pad is a no-op since the arg count is now full.
            check_call_signature(ctx, *fid, &mut hir_args, span);
        }
        HirCallTarget::Builtin(bid) => {
            check_builtin_signature(ctx, *bid, &hir_args, span);
        }
        _ => {}
    }
    let ty = resolve_return_type(ctx, &target);
    ctx.make_call(span, ty, target, hir_args, callee.span)
}

/// Lower `f(args)` where `f` is a binding of `HirType::Function` — an
/// indirect call through the function value. The callee read is lowered via
/// the ordinary identifier path, the arguments are checked against the
/// callee's stamped `FunctionSig`, and the call types by the signature's
/// return type.
fn indirect_call(ctx: &mut LowerCtx, name: &str, args: &[AstExpression], span: Span) -> HirExpr {
    let callee = crate::hir_builder::expr::leaves::identifier::check(ctx, name, span);
    let HirType::Function(sig) = callee.ty.clone() else {
        // The caller only enters here for a `Function`-typed binding.
        return ctx.make_error(span, HirType::Unit);
    };
    let mut hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    check_indirect_signature(ctx, &sig, &mut hir_args, span);
    let ret = (*sig.return_type).clone();
    ctx.make_call(
        span,
        ret,
        HirCallTarget::Indirect(Box::new(callee)),
        hir_args,
        span,
    )
}

/// Outcome of resolving a bare-identifier callee: either the call is
/// fully lowered already (SIMD constructor, or an error placeholder), or
/// it produced a `HirCallTarget` for the shared arity/return-type tail.
enum IdentTarget {
    Ready(HirExpr),
    Target(HirCallTarget),
}

/// Resolve a bare-identifier callee to its call target.
///
/// Priority: builtin (`exit`, `sleep`, `now`, `abs`) wins first because
/// user programs can't shadow it, then user function, then import alias;
/// an unknown name diagnoses and yields an error node.
fn resolve_identifier_target(
    ctx: &mut LowerCtx,
    name: &str,
    args: &[AstExpression],
    callee_span: Span,
    span: Span,
) -> IdentTarget {
    // `__`-prefixed names are stdlib-internal; user code reaches them
    // through their method-form receiver.
    if !ctx.is_stdlib_module && name.starts_with(axle_hir::naming::INTERNAL_PREFIX) {
        ctx.err(SemanticError::reserved_internal_identifier(
            name,
            callee_span,
        ));
        ctx.walk_args_for_errors(args);
        return IdentTarget::Ready(ctx.make_error(span, HirType::Unit));
    }
    // Trusted unchecked array access `getUnchecked(arr, i)` /
    // `setUnchecked(arr, i, v)`: lowers to an `Elided`-guard index
    // read / write. Reserved names, gated to `unsafe` (E0708).
    if let Some(call) = unchecked_index::try_unchecked_access(ctx, name, args, span) {
        return IdentTarget::Ready(call);
    }
    // SIMD literal-list constructor `f32x8(1.0, 2.0, …)`, dispatched by
    // name shape: lowers straight to a `VectorBuiltin{LiteralConstruct}`.
    if let Some(call) = vector_builtins::try_vector_construct(ctx, name, args, span) {
        return IdentTarget::Ready(call);
    }
    // A name bound to a function *value* (a local / parameter holding a
    // lambda or function reference) is called indirectly through the
    // pointer — `cmp(a, b)` inside `sortBy`, or `f(3)` after `let f = …`.
    // Checked before the free-function cascade so a function-typed binding
    // shadows a same-named top-level function.
    if matches!(
        ctx.fn_ctx.scope.lookup(name).map(|s| &s.ty),
        Some(HirType::Function(_))
    ) {
        return IdentTarget::Ready(indirect_call(ctx, name, args, span));
    }
    // The builtin → user fn → import alias → unknown cascade lives in
    // `LowerCtx::resolve_callable` — a single source of truth, so a new
    // resolution path touches one site instead of every caller.
    match ctx.resolve_callable(name) {
        CallableResolution::Builtin(id) => {
            ctx.note_builtin_usage(id);
            IdentTarget::Target(HirCallTarget::Builtin(id))
        }
        CallableResolution::Function(id) => IdentTarget::Target(HirCallTarget::Function(id)),
        CallableResolution::OpaqueImport => {
            // Sentinel id: every consumer (codegen, LSP, exception_check,
            // may_throw) matches `HirCallTarget::Import(_)` with the
            // wildcard and rejects the call, so this sentinel id is never
            // observed.
            IdentTarget::Target(HirCallTarget::Import(axle_hir::ImportId::new(0)))
        }
        CallableResolution::MethodImport { class, method } => {
            ctx.err(SemanticError::imported_name_is_method(
                &method,
                &class,
                callee_span,
            ));
            ctx.walk_args_for_errors(args);
            IdentTarget::Ready(ctx.make_error(span, HirType::Unit))
        }
        CallableResolution::Unknown => {
            ctx.err(SemanticError::undefined_function(name, callee_span));
            ctx.walk_args_for_errors(args);
            IdentTarget::Ready(ctx.make_error(span, HirType::Unit))
        }
    }
}

/// Lower `path::name(args)`. A module-qualified or cross-crate function
/// call is resolved first; otherwise the path is an enum-variant
/// constructor (`Enum::Variant(args)`). Anything else is not callable.
fn scoped_path_call(
    ctx: &mut LowerCtx,
    namespace: &AstExpression,
    name: &str,
    callee: &AstExpression,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // Rust-style module imports: when the leftmost identifier of the
    // chain is a registered module alias (`use std::math;` → `math`),
    // flatten to `"a::b::c::name"` and resolve against `functions_by_name`
    // (the qualified entries were pre-synthesised by
    // `synthesize_module_namespace`). The cross-crate case mirrors it
    // against a declared dependency's exported functions.
    if let Some(segments) = flatten_scoped_path(namespace, name) {
        let root = &segments[0];
        if ctx.naming.ids.lookup_module_alias(root).is_some() {
            return module_alias_call(ctx, &segments, callee, args, span);
        }
        if let Some(&dep_id) = ctx.dep_aliases.get(root) {
            return cross_crate_call(ctx, dep_id, root, &segments, callee, args, span);
        }
    }
    if let Some(call) = super::enum_ctor::try_path(ctx, namespace, name, args, span) {
        return call;
    }
    // Class static method via `::` — `ClassName::staticMethod(args)`,
    // `Console::println(…)`, `Shared::wrap(x)`, … When the namespace is a
    // bare identifier naming a class / intrinsic / builtin / vector type,
    // route to the same static dispatch as the legacy `ClassName.method()`
    // dot form. Sits after the enum-variant check so `Enum::Variant` is
    // not mistaken for a (missing) static method.
    if let ExpressionKind::Identifier(class_name) = &namespace.kind {
        if let Some(call) =
            crate::hir_builder::expr::dispatch::calls::static_call::static_identifier_call(
                ctx,
                class_name,
                name,
                callee.span,
                args,
                span,
            )
        {
            return call;
        }
    }
    // Not an enum variant or static method — diagnose the args, then the
    // bad callee.
    let _ = convert_expression(ctx, callee);
    ctx.walk_args_for_errors(args);
    ctx.err(SemanticError::callee_not_callable(callee.span));
    ctx.make_error(span, HirType::Unit)
}

/// Resolve `alias::…::leaf(args)` against the pre-synthesised qualified
/// function table.
fn module_alias_call(
    ctx: &mut LowerCtx,
    segments: &[String],
    callee: &AstExpression,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let qualified = segments.join("::");
    let Some(fid) = ctx.naming.ids.lookup_function(&qualified) else {
        ctx.err(SemanticError::undefined_function(&qualified, callee.span));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    };
    build_function_call(ctx, fid, callee, args, span)
}

/// Resolve `dep::…::leaf(args)` against the declared dependency's exports,
/// rejecting a private or missing item.
fn cross_crate_call(
    ctx: &mut LowerCtx,
    dep_id: axle_hir::CrateId,
    root: &str,
    segments: &[String],
    callee: &AstExpression,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    use crate::hir_builder::exports::CrateItem;
    let item = segments.last().cloned().unwrap_or_default();
    match ctx.exports.resolve(dep_id, &item) {
        CrateItem::Function(fid) => build_function_call(ctx, fid, callee, args, span),
        CrateItem::Private => {
            ctx.err(SemanticError::crate_item_not_public(
                root,
                &item,
                callee.span,
            ));
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, HirType::Unit)
        }
        _ => {
            ctx.err(SemanticError::crate_item_not_found(
                root,
                &item,
                callee.span,
            ));
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, HirType::Unit)
        }
    }
}

/// Lower a resolved-`fid` call: convert args, run arity/widening checks,
/// build the `Call` node typed by the callee's return type.
fn build_function_call(
    ctx: &mut LowerCtx,
    fid: axle_hir::FunctionId,
    callee: &AstExpression,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let mut hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    pad_optional_args(ctx, fid, &mut hir_args, span, &[]);
    check_call_signature(ctx, fid, &mut hir_args, span);
    let ty = fn_return_type(ctx, fid);
    ctx.make_call(
        span,
        ty,
        HirCallTarget::Function(fid),
        hir_args,
        callee.span,
    )
}

/// Flatten a `ScopedPath` chain (`a::b::c::name`) into its segment
/// list `["a","b","c","name"]`. Returns `None` if any link in the
/// chain is not a bare identifier or another `ScopedPath` — the
/// caller falls back to the existing enum-variant / not-callable
/// diagnostics.
fn flatten_scoped_path(ns: &AstExpression, leaf: &str) -> Option<Vec<String>> {
    let mut segments: Vec<String> = vec![leaf.to_string()];
    let mut current = ns;
    loop {
        match &current.kind {
            ExpressionKind::Identifier(n) => {
                segments.push(n.clone());
                break;
            }
            ExpressionKind::ScopedPath { namespace, name } => {
                segments.push(name.clone());
                current = namespace;
            }
            _ => return None,
        }
    }
    segments.reverse();
    Some(segments)
}
