//! `f(args)` — free-function call lowering.

use crate::error::SemanticError;
use crate::hir_builder::ctx::{CallableResolution, LowerCtx};
use crate::hir_builder::expr::convert_expression;
use axle_ast::{AxleType, Expression as AstExpression, ExpressionKind};
use axle_diagnostics::Span;
use axle_hir::{HirCallTarget, HirExpr, HirType};

use crate::hir_builder::expr::dispatch::calls::return_ty::{fn_return_type, resolve_return_type};
use crate::hir_builder::expr::dispatch::calls::signature::{
    check_builtin_signature, check_call_signature, check_indirect_signature,
};
use crate::hir_builder::expr::dispatch::calls::{
    lambda_args, named_args, unchecked_index, vector_builtins,
};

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
        ExpressionKind::ScopedPath {
            namespace,
            name,
            generic_args,
        } => {
            return scoped_path_call(ctx, namespace, name, generic_args, callee, args, span);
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
    let mut hir_args: Vec<HirExpr> = lambda_args::convert_fn_args(ctx, &target, args);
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
        let callee = crate::hir_builder::expr::leaves::identifier::check(ctx, name, span);
        return IdentTarget::Ready(indirect_call(ctx, callee, args, span));
    }
    // The builtin → user fn → import alias → unknown cascade lives in
    // `LowerCtx::resolve_callable` — a single source of truth, so a new
    // resolution path touches one site instead of every caller.
    match ctx.resolve_callable(name) {
        CallableResolution::Builtin(id) => IdentTarget::Target(HirCallTarget::Builtin(id)),
        CallableResolution::Function(id) => IdentTarget::Target(HirCallTarget::Function(id)),
        // A name that resolves nowhere is reported at the call the author
        // wrote — including one a `use` bound from a path holding nothing.
        // Lowering it to a sentinel `HirCallTarget::Import` instead would defer
        // a resolution nothing later performs: `check` would pass and codegen
        // would refuse the target it cannot lower. A codegen `Unsupported` is a
        // feature sema should have refused (CONV-001), and this is the refusal.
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

/// Lower `path::name(args)`. A module-qualified or cross-crate function
/// call is resolved first; otherwise the path is an enum-variant
/// constructor (`Enum::Variant(args)`). Anything else is not callable.
#[allow(clippy::too_many_arguments)]
fn scoped_path_call(
    ctx: &mut LowerCtx,
    namespace: &AstExpression,
    name: &str,
    generic_args: &[axle_ast::AxleType],
    callee: &AstExpression,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // `Box<i32>::kindName(…)` — the namespace names an **instantiation**, and
    // an instantiation is the only thing with bodies to call: a template's
    // methods are never emitted, which is what E0759 refuses the argument-less
    // form for. Resolved through the same door a `Box<i32>` annotation goes
    // through, so the call reaches the copy whose bodies exist.
    if !generic_args.is_empty() {
        if let ExpressionKind::Identifier(class_name) = &namespace.kind {
            // Peeled: a class type is `HeapOwned<User(id)>`, and the id is
            // what a static dispatch is keyed on.
            if let Some(instance) = crate::hir_builder::stdlib_class::try_instantiate(
                ctx,
                class_name,
                generic_args,
                span,
            )
            .and_then(|ty| ty.peel_class_id())
            {
                return crate::hir_builder::expr::dispatch::calls::static_call::static_method_call(
                    ctx,
                    instance,
                    name,
                    callee.span,
                    args,
                    span,
                );
            }
        }
        // The head named no generic class. Fall through: the ordinary path
        // resolution below reports what it is instead, rather than this
        // inventing a second diagnostic for the same name.
    }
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
    let stripped = named_args::strip(
        ctx,
        &callee_name(callee),
        &named_args::param_names_of(ctx, fid),
        args,
    );
    let args = stripped.as_deref().unwrap_or(args);
    let mut hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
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
            ExpressionKind::ScopedPath {
                namespace, name, ..
            } => {
                segments.push(name.clone());
                current = namespace;
            }
            _ => return None,
        }
    }
    segments.reverse();
    Some(segments)
}

#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;

    fn codes(errs: &[crate::error::SemanticError]) -> Vec<ErrorCode> {
        errs.iter().map(|e| e.code).collect()
    }

    /// Calling a name with no matching top-level function reports E0002
    /// (`undefined_function`), not a generic "not callable" message —
    /// the resolution cascade's final `Unknown` arm.
    #[test]
    fn test_call_undefined_function_reports_e0002() {
        let src = "fn main() : i32 { return nonexistentFn(1, 2); }";
        let errs = crate::tests::analyze_code(src).expect_err("undefined callee must be rejected");
        assert!(codes(&errs).contains(&ErrorCode::E0002), "{errs:?}");
    }

    /// A `__`-prefixed callee is compiler/stdlib-reserved; user code
    /// naming it directly is rejected (E0002) rather than silently
    /// resolving into internal machinery.
    #[test]
    fn test_call_reserved_internal_identifier_reports_e0002() {
        let src = "fn main() : i32 { return __axle_internal(1); }";
        let errs =
            crate::tests::analyze_code(src).expect_err("reserved internal callee must be rejected");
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
        let errs = crate::tests::analyze_code(src)
            .expect_err("bare-imported static method call must be rejected");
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
        let errs =
            crate::tests::analyze_code(src).expect_err("turbofish on non-generic must be rejected");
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
    let s : string = id(\"hi\");\n\
    let n : i32 = id(42);\n\
    return n;\n\
}\n\
";
        let hir = crate::tests::analyze_code(src);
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
    let f : (i32) => i32 = (x : i32) => x * 2;\n\
    return f(21);\n\
}\n\
";
        let hir = crate::tests::analyze_code(src);
        assert!(
            hir.is_ok(),
            "an indirect call through a function-typed local must compile, got {:?}",
            hir.err()
        );
    }

    /// `print` / `println` are the prelude vocabulary: a bare call resolves
    /// straight to their `BuiltinId` with no `use` and no `Console::`
    /// qualifier. Before `BuiltinSpec::bare_prelude` this reported E0002
    /// (`bare_callable_builtin` only matched the raw `__println` spelling,
    /// which user code can never type).
    #[test]
    fn test_call_bare_print_and_println_resolve_without_use() {
        let src = "\
fn main() : void {\n\
    print(\"no newline\");\n\
    println(\"one\", \"two\", 3);\n\
}\n\
";
        let hir = crate::tests::analyze_code(src);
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
        let hir = crate::tests::analyze_code(src);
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
        let errs = crate::tests::analyze_code(src)
            .expect_err("a bare, unqualified `abs` must not resolve to the builtin");
        assert!(codes(&errs).contains(&ErrorCode::E0002), "{errs:?}");
    }
}
