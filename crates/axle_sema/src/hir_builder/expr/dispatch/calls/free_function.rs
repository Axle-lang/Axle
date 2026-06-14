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
        // `Enum::Variant(args)` — a scoped path applied to arguments. A
        // module-qualified function call is resolved first; otherwise the
        // path is an enum-variant constructor, lowered to `EnumCtor` with
        // arity + payload-type checks. Anything else is not callable.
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
                // Cross-crate qualified call `<dep>::…::item(args)` — the
                // root names a declared dependency. The leaf is resolved
                // against that crate's exported functions.
                if let Some(&dep_id) = ctx.dep_aliases.get(root) {
                    let item = segments.last().cloned().unwrap_or_default();
                    use crate::hir_builder::exports::CrateItem;
                    match ctx.exports.resolve(dep_id, &item) {
                        CrateItem::Function(fid) => {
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
                        CrateItem::Private => ctx.err(SemanticError::crate_item_not_public(
                            root,
                            &item,
                            callee.span,
                        )),
                        _ => ctx.err(SemanticError::crate_item_not_found(
                            root,
                            &item,
                            callee.span,
                        )),
                    }
                    ctx.walk_args_for_errors(args);
                    return ctx.make_error(span, HirType::Unit);
                }
            }
            let ns_resolved = match &namespace.kind {
                ExpressionKind::Identifier(n) => ctx.naming.ids.lookup_type(n),
                _ => None,
            };
            if let Some(ns_id) = ns_resolved {
                // Snapshot the enum variant (name, index, discriminant, field
                // types) under an immutable borrow before any `ctx.err`.
                let variant = ctx
                    .program
                    .types
                    .iter()
                    .find(|(id, _)| *id == ns_id)
                    .and_then(|(_, d)| match d {
                        axle_hir::HirTypeDef::Enum {
                            name: enum_name,
                            variants,
                            ..
                        } => variants
                            .iter()
                            .enumerate()
                            .find(|(_, v)| v.name == *name)
                            .map(|(i, v)| {
                                (
                                    enum_name.clone(),
                                    i as u32,
                                    v.discriminant,
                                    v.fields.clone(),
                                )
                            }),
                        _ => None,
                    });
                if let Some((enum_name, idx, disc, field_tys)) = variant {
                    return lower_enum_ctor(
                        ctx, ns_id, &enum_name, name, idx, disc, &field_tys, args, span,
                    );
                }
            }
            // Not an enum variant — diagnose the args, then the bad callee.
            let _ = convert_expression(ctx, callee);
            ctx.walk_args_for_errors(args);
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

/// Lower `Enum::Variant(args)` to a typed `HirExprKind::EnumCtor`, checking
/// payload arity and per-field assignability against the variant's declared
/// field types. A mismatch is a typed error but still yields a ctor node
/// typed `User(enum)` so downstream stays well-typed.
#[allow(clippy::too_many_arguments)]
fn lower_enum_ctor(
    ctx: &mut LowerCtx,
    enum_id: axle_hir::TypeId,
    enum_name: &str,
    variant: &str,
    variant_index: u32,
    discriminant: i64,
    field_tys: &[HirType],
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let payload: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    if payload.len() != field_tys.len() {
        ctx.err(SemanticError::enum_ctor_arity(
            enum_name,
            variant,
            field_tys.len(),
            payload.len(),
            span,
        ));
        return ctx.make_error(span, HirType::User(enum_id));
    }
    for (arg, fty) in payload.iter().zip(field_tys.iter()) {
        if matches!(arg.ty, HirType::Error) {
            continue;
        }
        if !ctx.is_assignable_in(
            &arg.ty,
            fty,
            crate::assignability::AssignContext::VariableInit,
        ) {
            let expected = ctx.pretty_type(fty);
            let got = ctx.pretty_type(&arg.ty);
            ctx.err(SemanticError::enum_ctor_arg_type(
                enum_name, variant, &expected, &got, arg.span,
            ));
        }
    }
    ctx.make_expr(
        span,
        HirType::User(enum_id),
        HirExprKind::EnumCtor {
            enum_ty: enum_id,
            variant_index,
            discriminant,
            payload,
        },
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
