//! `f(args)` — free-function call lowering.

use crate::error::SemanticError;
use crate::hir_builder::ctx::{CallableResolution, LowerCtx};
use crate::hir_builder::expr::convert_expression;
use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_diagnostics::Span;
use axle_hir::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirType};

use super::return_ty::{fn_return_type, resolve_return_type};
use super::signature::{check_builtin_signature, check_call_signature};
use super::vector_builtins;

pub(crate) fn function_call(
    ctx: &mut LowerCtx,
    callee: &AstExpression,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // Priority for resolving a callee named `name`:
    //   1. Builtin (`exit`, `sleep`, `now`, `abs`) — wins first
    //      because user programs can't shadow them.
    //   2. User function (top-level or method mangled).
    //   3. Otherwise emit a diagnostic and return HirExpr::error so
    //      the HIR builder can keep accumulating further errors
    //      without generating corrupted call targets.
    let target = match &callee.kind {
        ExpressionKind::Identifier(name) => {
            // `__`-prefixed names are stdlib-internal; user code reaches
            // them through their method-form receiver.
            if !ctx.is_stdlib_module && name.starts_with(axle_hir::naming::INTERNAL_PREFIX) {
                ctx.err(SemanticError::reserved_internal_identifier(
                    name,
                    callee.span,
                ));
                ctx.walk_args_for_errors(args);
                return ctx.make_error(span, HirType::Unit);
            }
            // SIMD literal-list constructor `f32x8(1.0, 2.0, …)`:
            // dispatched by name shape (parse_simd_vec_name). Lowers
            // straight to HirCallTarget::VectorBuiltin{op:LiteralConstruct}.
            if let Some(call) = vector_builtins::try_vector_construct(ctx, name, args, span) {
                return call;
            }
            // 4-arm cascade (builtin → user fn → import alias →
            // unknown) consolidated into `LowerCtx::resolve_callable`.
            // Single source of truth — adding a fifth resolution path
            // (e.g. lambdas) touches one site instead of every caller.
            match ctx.resolve_callable(name) {
                CallableResolution::Builtin(id) => {
                    ctx.note_builtin_usage(id);
                    HirCallTarget::Builtin(id)
                }
                CallableResolution::Function(id) => HirCallTarget::Function(id),
                CallableResolution::OpaqueImport => {
                    // Sentinel id: every consumer (codegen, LSP,
                    // exception_check, may_throw) matches
                    // `HirCallTarget::Import(_)` with the wildcard
                    // and rejects the call, so the id value is never
                    // observed. Allocating a fresh ImportId would
                    // require a sema-side import table for zero
                    // downstream gain — when import lowering ships
                    // (Lambda + Import are jointly Unsupported today)
                    // this site is the natural place to allocate.
                    HirCallTarget::Import(axle_hir::ImportId::new(0))
                }
                CallableResolution::Unknown => {
                    ctx.err(SemanticError::undefined_function(name, callee.span));
                    ctx.walk_args_for_errors(args);
                    return ctx.make_error(span, HirType::Unit);
                }
            }
        }
        // `Color::Green(args)` — a scoped path applied to arguments.
        // Today the only legitimate scoped-path kind is an enum variant,
        // and variant *constructors* (the ones that carry payload data)
        // aren't lowered yet — `aggregates::scoped_path` only emits the
        // tag index for nullary variants. Surface a typed E0001 with a
        // pointed hint instead of letting `callee_not_callable` make the
        // user think the syntax is wrong; a separate roadmap item ships
        // the actual `EnumVariantCtor` lowering.
        ExpressionKind::ScopedPath { namespace, name } => {
            // Rust-style module imports: if the leftmost identifier
            // of the `ScopedPath` chain is a registered module alias
            // (`use std::math;` → `math`), flatten the chain to
            // `"a::b::c::name"` and resolve it directly against
            // `functions_by_name`. The qualified entries were
            // pre-synthesised by `synthesize_module_namespace`.
            if let Some(segments) = flatten_scoped_path(namespace, name) {
                let root = &segments[0];
                if ctx.naming.ids.lookup_module_alias(root).is_some() {
                    let qualified = segments.join("::");
                    if let Some(fid) = ctx.naming.ids.lookup_function(&qualified) {
                        let mut hir_args: Vec<HirExpr> =
                            args.iter().map(|a| convert_expression(ctx, a)).collect();
                        check_call_signature(ctx, fid, &mut hir_args, span);
                        let ty = fn_return_type(ctx, fid);
                        return ctx.make_expr(
                            span,
                            ty,
                            HirExprKind::Call(HirCallExpr {
                                target: HirCallTarget::Function(fid),
                                args: hir_args,
                                callee_span: callee.span,
                                effect: Default::default(),
                            }),
                        );
                    }
                    ctx.err(SemanticError::undefined_function(&qualified, callee.span));
                    ctx.walk_args_for_errors(args);
                    return ctx.make_error(span, HirType::Unit);
                }
            }
            let _ = convert_expression(ctx, callee);
            ctx.walk_args_for_errors(args);
            let ns_resolved = match &namespace.kind {
                ExpressionKind::Identifier(n) => ctx.naming.ids.lookup_type(n),
                _ => None,
            };
            if let Some(ns_id) = ns_resolved {
                let def_match = ctx
                    .program
                    .types
                    .iter()
                    .find(|(id, _)| *id == ns_id)
                    .map(|(_, d)| d.clone());
                if let Some(axle_hir::HirTypeDef::Enum {
                    name: enum_name,
                    variants,
                    ..
                }) = def_match
                {
                    if variants.iter().any(|v| v.name == *name) {
                        ctx.err(SemanticError::enum_variant_ctor_unsupported(
                            &enum_name, name, span,
                        ));
                        return ctx.make_error(span, HirType::Unit);
                    }
                }
            }
            ctx.err(SemanticError::callee_not_callable(callee.span));
            return ctx.make_error(span, HirType::Unit);
        }
        _ => {
            let _ = convert_expression(ctx, callee);
            ctx.err(SemanticError::callee_not_callable(callee.span));
            ctx.walk_args_for_errors(args);
            return ctx.make_error(span, HirType::Unit);
        }
    };
    let mut hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    // Arity + arg-type checks so callers with the wrong shape surface
    // E0006 / E0001 here rather than blowing up in codegen.
    // `check_call_signature` may also rewrite individual args with an
    // implicit-widening `Cast` so codegen sees the right LLVM type.
    match &target {
        HirCallTarget::Function(fid) => {
            check_call_signature(ctx, *fid, &mut hir_args, span);
        }
        HirCallTarget::Builtin(bid) => {
            check_builtin_signature(ctx, *bid, &hir_args, span);
        }
        _ => {}
    }
    let ty = resolve_return_type(ctx, &target);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Call(HirCallExpr {
            target,
            args: hir_args,
            callee_span: callee.span,
            effect: Default::default(),
        }),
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
