//! `f(args)` — free-function call lowering.

use axle_common::abi::stdlib_naming;
use axle_diagnostics::Span;
use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;

use axle_ast::expression::{Expression as AstExpression, ExpressionKind};
use axle_ast::types::AxleType;
use axle_hir::expr::{HirCallTarget, HirExpr};

use super::scoped_call;
use crate::error::SemanticError;
use crate::hir_builder::ctx::{CallableResolution, LowerCtx};
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::return_ty::resolve_return_type;
use crate::hir_builder::expr::dispatch::calls::signature::{
    check_builtin_signature, check_call_signature, check_indirect_signature,
};
use crate::hir_builder::expr::dispatch::calls::{
    arg_slots, checked_narrow, named_args, unchecked_index, vector_builtins, word_access,
};
use crate::hir_builder::expr::leaves::identifier;
use crate::hir_builder::{stdlib_class, types};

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
    // `narrowChecked<T>(x)` — the checked narrowing. Intercepted here rather than
    // in `resolve_identifier_target` because the target type is the
    // turbofish, which only this scope holds.
    if let ExpressionKind::Identifier(name) = &callee.kind {
        if let Some(call) = checked_narrow::try_checked_narrow(ctx, name, generic_args, args, span)
        {
            return call;
        }
    }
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
        ExpressionKind::ScopedPath {
            namespace,
            name,
            generic_args,
        } => {
            return scoped_call::ScopedCall {
                namespace,
                name,
                generic_args,
                callee,
                args,
                span,
            }
            .lower(ctx);
        }
        // Any other callee shape is lowered as a value; if it types as a
        // function it is called indirectly (`arr[i](x)`, `makeFn()(x)`, a
        // function-typed field read), otherwise it is genuinely not callable.
        _ => {
            let lowered = convert_expression(ctx, callee);
            if matches!(lowered.ty, HirType::Function(_)) {
                return indirect_call(ctx, lowered, args, span);
            }
            ctx.err(SemanticError::callee_not_callable(callee.span));
            ctx.walk_args_for_errors(args);
            return ctx.make_error(span, HirType::Unit);
        }
    };
    lower_resolved_call(ctx, target, callee, args, generic_args, span)
}

/// The tail every resolved call shares, whether the callee was a bare name or
/// a module / crate path: labels, slot-typed arguments, the turbofish, the
/// monomorphisation of a generic callee, the signature check and the return
/// type. One door, so a path-qualified call to a generic function reaches its
/// instance exactly as a bare one does.
fn lower_resolved_call(
    ctx: &mut LowerCtx,
    target: HirCallTarget,
    callee: &AstExpression,
    args: &[AstExpression],
    generic_args: &[AxleType],
    span: Span,
) -> HirExpr {
    // Argument labels are checked against the resolved callee's parameters and
    // then removed, so everything below sees a positional list. `args` is
    // rebound rather than the labels being tolerated downstream: a label that
    // survives is refused by the general expression lowering (E0745), which is
    // what keeps an unchecked one from reading as correct.
    let stripped = match &target {
        HirCallTarget::Function(fid) => named_args::strip(
            ctx,
            &callee_name(callee),
            &named_args::param_names_of(ctx, *fid),
            args,
        ),
        _ => None,
    };
    let args = stripped.as_deref().unwrap_or(args);
    let mut hir_args: Vec<HirExpr> = arg_slots::convert_fn_args(ctx, &target, args);
    // Explicit type arguments from a turbofish call `f<T>(…)`. When present
    // they pin the monomorphisation directly, so a free fn whose `T` appears
    // only in the body (uninferrable from the value args) becomes callable.
    let explicit: Vec<HirType> = generic_args
        .iter()
        .map(|t| types::resolve_type(ctx, t, span))
        .collect();
    // A turbofish on a non-generic callee (`f<i32>()` where `f` has no type
    // params) is refused rather than its arguments silently dropped.
    let targets_a_generic = match &target {
        HirCallTarget::Function(fid) => is_generic(ctx, *fid),
        _ => false,
    };
    if !explicit.is_empty() && !targets_a_generic {
        ctx.err(SemanticError::type_args_on_non_generic(
            &callee_name(callee),
            span,
        ));
        return ctx.make_error(span, HirType::Unit);
    }
    // A generic free function (`fn id<T>(…)`) dispatches to a per-call
    // monomorphised copy: infer the concrete type arguments from the argument
    // types and retarget the call to the specialised function. The abstract
    // template is skipped by codegen, so the call must reach the instance.
    let Some(target) = monomorphised_target(ctx, target, &hir_args, &explicit, span) else {
        return ctx.make_error(span, HirType::Unit);
    };
    // Arity + arg-type checks so callers with the wrong shape surface
    // E0006 / E0001 here rather than blowing up in codegen.
    // `check_call_signature` may also rewrite individual args with an
    // implicit-widening `Cast` so codegen sees the right LLVM type.
    match &target {
        HirCallTarget::Function(fid) => check_call_signature(ctx, *fid, &mut hir_args, span),
        HirCallTarget::Builtin(bid) => check_builtin_signature(ctx, *bid, &hir_args, span),
        _ => {}
    }
    let ty = resolve_return_type(ctx, &target);
    ctx.make_call(span, ty, target, hir_args, callee.span)
}

/// Retarget a generic free-function call to its per-call instance; every other
/// target passes through. `None` when the instantiation was refused, its
/// diagnostic already pushed.
fn monomorphised_target(
    ctx: &mut LowerCtx,
    target: HirCallTarget,
    hir_args: &[HirExpr],
    explicit: &[HirType],
    span: Span,
) -> Option<HirCallTarget> {
    let HirCallTarget::Function(fid) = target else {
        return Some(target);
    };
    if !is_generic(ctx, fid) || !takes_arity(ctx, fid, hir_args.len()) {
        return Some(HirCallTarget::Function(fid));
    }
    let explicit = (!explicit.is_empty()).then_some(explicit);
    stdlib_class::monomorphise_free_fn_call(ctx, fid, hir_args, explicit, span)
        .map(HirCallTarget::Function)
}

/// Whether `fid` declares type parameters. A `fid` with no pushed function
/// answers `false`.
fn is_generic(ctx: &LowerCtx, fid: FunctionId) -> bool {
    ctx.program
        .functions
        .get(fid.0 as usize)
        .is_some_and(|f| !f.type_params.is_empty())
}

/// Whether `fid` takes `arity` arguments. A generic call with the wrong count
/// is left unspecialised for `check_call_signature`, which reports the truer
/// E0006 rather than a spurious "cannot infer type argument".
fn takes_arity(ctx: &LowerCtx, fid: FunctionId, arity: usize) -> bool {
    ctx.program
        .functions
        .get(fid.0 as usize)
        .is_some_and(|f| f.params.len() == arity)
}

/// Lower `f(args)` where the already-lowered `callee` is a `HirType::Function`
/// value — an indirect call through the function value. The callee may be any
/// expression that types as a function (a local / parameter, an `arr[i]` read,
/// a `makeFn()` result, a function-typed field). The arguments are checked
/// against the callee's stamped `FunctionSig`, and the call types by the
/// signature's return type.
fn indirect_call(
    ctx: &mut LowerCtx,
    callee: HirExpr,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let HirType::Function(sig) = callee.ty.clone() else {
        // The caller only enters here for a `Function`-typed callee value.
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
    if !ctx.opts.is_stdlib_module && name.starts_with(stdlib_naming::INTERNAL_PREFIX) {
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
    if let Some(call) = word_access::try_word_access(ctx, name, args, span) {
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
        let callee = identifier::check(ctx, name, span);
        return IdentTarget::Ready(indirect_call(ctx, callee, args, span));
    }
    // The builtin → user fn → import alias → unknown cascade lives in
    // `LowerCtx::resolve_callable` — a single source of truth, so a new
    // resolution path touches one site instead of every caller.
    match ctx.resolve_callable(name) {
        CallableResolution::Builtin(id) => IdentTarget::Target(HirCallTarget::Builtin(id)),
        CallableResolution::Function(id) => IdentTarget::Target(HirCallTarget::Function(id)),
        // A name that resolves nowhere is reported at the call the author
        // wrote, including one a `use` bound from a path holding nothing. A
        // sentinel `Import` target would defer a resolution nothing later
        // performs: `check` would pass and codegen would refuse.
        CallableResolution::Unknown => {
            ctx.err(SemanticError::undefined_function(name, callee_span));
            ctx.walk_args_for_errors(args);
            IdentTarget::Ready(ctx.make_error(span, HirType::Unit))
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
    }
}

/// Lower a call to the function `fid` a module or crate path resolved, through
/// the same tail as a bare-name call. The turbofish is the one the path's leaf
/// carries (`dep::id<i32>(x)`).
pub(crate) fn build_function_call(
    ctx: &mut LowerCtx,
    fid: FunctionId,
    callee: &AstExpression,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let generic_args: &[AxleType] = match &callee.kind {
        ExpressionKind::ScopedPath { generic_args, .. } => generic_args,
        _ => &[],
    };
    lower_resolved_call(
        ctx,
        HirCallTarget::Function(fid),
        callee,
        args,
        generic_args,
        span,
    )
}

/// The callee as the user wrote it, for a diagnostic that has to name it. A
/// callee shape with no single name (an indirect call through a value) renders
/// empty rather than inventing one — the argument-name diagnostics that use it
/// are only reachable from a resolved function anyway.
fn callee_name(callee: &AstExpression) -> String {
    match &callee.kind {
        ExpressionKind::Identifier(n) => n.clone(),
        ExpressionKind::ScopedPath { name, .. } => name.clone(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use crate::error::{ErrorCode, SemanticError};
    use crate::tests::analyze_code;

    fn codes(errs: &[SemanticError]) -> Vec<ErrorCode> {
        errs.iter().map(|e| e.code).collect()
    }

    /// Calling a name with no matching top-level function reports E0002
    /// (`undefined_function`), not a generic "not callable" message —
    /// the resolution cascade's final `Unknown` arm.
    #[test]
    fn test_call_undefined_function_reports_e0002() {
        let src = "fn main() : i32 { return nonexistentFn(1, 2); }";
        let errs = analyze_code(src).expect_err("undefined callee must be rejected");
        assert!(codes(&errs).contains(&ErrorCode::E0002), "{errs:?}");
    }

    /// A `__`-prefixed callee is compiler/stdlib-reserved; user code
    /// naming it directly is rejected (E0002) rather than silently
    /// resolving into internal machinery.
    #[test]
    fn test_call_reserved_internal_identifier_reports_e0002() {
        let src = "fn main() : i32 { return __axle_internal(1); }";
        let errs = analyze_code(src).expect_err("reserved internal callee must be rejected");
        assert!(codes(&errs).contains(&ErrorCode::E0002), "{errs:?}");
    }

    /// `use std::numeric::math::floorToInt;` brings in a *static method*
    /// name, not a free function — calling it bare is rejected (E0002),
    /// pointing at the qualified `Math::floorToInt(...)` form instead of
    /// silently degrading to a void import.
    #[test]
    fn test_call_imported_static_method_name_reports_e0002() {
        let src = "\
use std::numeric::math::floorToInt;\n\
fn main() : i32 {\n\
    let r : i32 = floorToInt(3.5) as i32;\n\
    return r;\n\
}\n\
";
        let errs =
            analyze_code(src).expect_err("bare-imported static method call must be rejected");
        assert!(codes(&errs).contains(&ErrorCode::E0002), "{errs:?}");
    }

    /// `add<i32>(1, 2)` where `add` has no type parameters at all —
    /// a turbofish on a non-generic callee is rejected (E0608) rather
    /// than silently dropped.
    #[test]
    fn test_turbofish_on_non_generic_function_reports_e0608() {
        let src = "\
pub fn add(a : i32, b : i32) : i32 { return a + b; }\n\
fn main() : i32 { return add<i32>(1, 2); }\n\
";
        let errs = analyze_code(src).expect_err("turbofish on non-generic must be rejected");
        assert!(codes(&errs).contains(&ErrorCode::E0608), "{errs:?}");
    }

    /// A generic free function is monomorphised per call site: `id("hi")`
    /// and `id(42)` each resolve to a specialised copy distinct from the
    /// abstract template, and both calls type-check cleanly.
    #[test]
    fn test_generic_free_function_call_monomorphises_per_site() {
        let src = "\
fn id<T>(v : T) : T { return v; }\n\
fn main() : i32 {\n\
    var s : string = id(\"hi\");\n\
    var n : i32 = id(42);\n\
    return n;\n\
}\n\
";
        let hir = analyze_code(src);
        assert!(
            hir.is_ok(),
            "generic free function call must monomorphise cleanly, got {:?}",
            hir.err()
        );
        let hir = hir.expect("checked above");
        // The abstract template stays generic (`type_params` non-empty);
        // at least one *other* function must be the concrete instance,
        // proving a specialised copy was actually created rather than
        // the call resolving straight back to the template.
        let template = hir
            .functions
            .iter()
            .find(|f| f.name.ends_with("id") && !f.type_params.is_empty())
            .expect("the generic template itself must still be present");
        let instance_count = hir
            .functions
            .iter()
            .filter(|f| f.name.contains("id") && f.id != template.id && f.type_params.is_empty())
            .count();
        assert!(
            instance_count >= 1,
            "expected at least one monomorphised `id` instance distinct from the template"
        );
    }

    /// A name bound to a function *value* (a local holding a lambda) is
    /// called indirectly through the pointer: `f(3)` after `let f : (i32)
    /// => i32 = …;` resolves via `HirCallTarget::Indirect`, not a
    /// top-level function lookup.
    #[test]
    fn test_call_through_function_typed_local_is_indirect() {
        let src = "\
fn main() : i32 {\n\
    var f : (i32) => i32 = (x : i32) => x * 2;\n\
    return f(21);\n\
}\n\
";
        let hir = analyze_code(src);
        assert!(
            hir.is_ok(),
            "an indirect call through a function-typed local must compile, got {:?}",
            hir.err()
        );
    }

    /// `print` / `println` are the prelude vocabulary: a bare call resolves
    /// straight to their `BuiltinId` with no `use` and no `Console::`
    /// qualifier, through `BuiltinSpec::bare_prelude` — the raw `__println`
    /// spelling is one user code can never type.
    #[test]
    fn test_call_bare_print_and_println_resolve_without_use() {
        let src = "\
fn main() : void {\n\
    print(\"no newline\");\n\
    println(\"one\", \"two\", 3);\n\
}\n\
";
        let hir = analyze_code(src);
        assert!(
            hir.is_ok(),
            "bare print/println must resolve to the builtin with no `use`, got {:?}",
            hir.err()
        );
    }

    /// `eprint` / `eprintln` join the bare prelude alongside `print` /
    /// `println` — same variadic typed-print dispatch, routed to stderr.
    #[test]
    fn test_call_bare_eprint_and_eprintln_resolve_without_use() {
        let src = "\
fn main() : void {\n\
    eprint(\"no newline\");\n\
    eprintln(\"failed: \", 42);\n\
}\n\
";
        let hir = analyze_code(src);
        assert!(
            hir.is_ok(),
            "bare eprint/eprintln must resolve to the builtin with no `use`, got {:?}",
            hir.err()
        );
    }

    /// A builtin NOT flagged `bare_prelude` stays qualifier-only: `abs` is a
    /// common enough word that a bare call must keep reporting E0002 rather
    /// than silently resolving to the bit-twiddling builtin. Guards against
    /// `bare_callable_builtin` widening past the four-name prelude vocabulary.
    #[test]
    fn test_call_bare_abs_still_reports_e0002() {
        let src = "fn main() : i32 { return abs(-3); }";
        let errs = analyze_code(src)
            .expect_err("a bare, unqualified `abs` must not resolve to the builtin");
        assert!(codes(&errs).contains(&ErrorCode::E0002), "{errs:?}");
    }
}
