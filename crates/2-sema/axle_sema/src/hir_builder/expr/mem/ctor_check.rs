//! Constructor-signature validation for `new Class(args)` /
//! `Shared<Class>(args)` / compiler-inserted arena allocations.
//!
//! Entry point: [`check_ctor_signature_on`]. Resolves the ctor the
//! allocation site actually runs — the class's own, or the nearest
//! ancestor's when the class declares none (mirroring codegen's
//! `invoke_ctor` base-chain walk) — validates arity + per-arg
//! assignability, and applies the same implicit-widening casts a
//! regular call site gets. Exit invariant: the HIR args match the
//! resolved ctor's LLVM signature, so the emitted call passes module
//! verification.

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls;
use crate::hir_builder::expr::leaves::literals;
use axle_diagnostics::Span;
use axle_hir::{naming, HirExpr, HirType, TypeId};

/// Validate `new Class(args)` against the class's constructor signature.
///
/// The constructor lives as a top-level `HirFunction` named
/// `Class::__ctor` after synthesis (`naming::ctor_of`). Its first
/// parameter is the receiver `self`, which `new Class(…)` supplies
/// implicitly — user args compare against `params.len() - 1`. No-op
/// when the ctor hasn't been registered yet (forward reference /
/// parameterless default).
/// Looks the ctor up via the **instance**'s method table (`new` key)
/// before falling back to the bare-name function lookup —
/// generic-class instantiations like `Box<i32>` carry a cloned ctor
/// whose params have already been substituted (`T → i32`), and that's
/// the signature the call site must compare against, not the
/// template's.
pub(super) fn check_ctor_signature_on(
    ctx: &mut LowerCtx,
    class_name: &str,
    class_id: TypeId,
    args: &mut Vec<HirExpr>,
    span: Span,
) {
    if let Some(param_types) = ctor_user_param_types_on(ctx, class_name, class_id) {
        if check_arity(ctx, param_types.len(), args.len(), span) {
            check_arg_types(ctx, args, &param_types);
        }
        return;
    }
    // No own ctor: the nearest ancestor's runs at the allocation site
    // (codegen resolves it through the same base-chain walk in
    // `invoke_ctor`), so the call must match THAT signature or the
    // emitted LLVM call fails module verification. A site one trailing
    // `string` short — `Boom()` on an exception subclass inheriting
    // `Exception::__ctor(self, message)` — gets the class name as its
    // default message.
    let Some(param_types) = inherited_ctor_user_param_types(ctx, class_id) else {
        return;
    };
    if args.len() + 1 == param_types.len() && param_types.last() == Some(&HirType::String) {
        args.push(literals::string_literal(ctx, class_name, span));
    }
    if check_arity(ctx, param_types.len(), args.len(), span) {
        check_arg_types(ctx, args, &param_types);
    }
}

/// User-visible parameter types of the nearest ancestor ctor — the
/// constructor `new Class(args)` actually runs when the class declares
/// none of its own. Mirrors the base-chain walk codegen's `invoke_ctor`
/// performs at the allocation site, probing each ancestor's method
/// table under `CTOR_NAME` (exception roots synthesise a real `__ctor`
/// there, so a user exception resolves the base `Exception` ctor).
fn inherited_ctor_user_param_types(ctx: &LowerCtx, class_id: TypeId) -> Option<Vec<HirType>> {
    let (_, def) = ctx.program.types.get(class_id.0 as usize)?;
    let mut probe = match def {
        axle_hir::HirTypeDef::Class { base, .. } | axle_hir::HirTypeDef::Exception { base, .. } => {
            *base
        }
        _ => None,
    };
    while let Some(c) = probe {
        if let Some(entry) = ctx
            .naming
            .sigs
            .method_tables
            .get(&c)
            .and_then(|t| t.get(naming::CTOR_NAME))
            .and_then(|v| v.first())
        {
            let func = ctx.program.functions.get(entry.function.0 as usize)?;
            return Some(func.params.iter().skip(1).map(|p| p.ty.clone()).collect());
        }
        probe = ctx
            .program
            .types
            .get(c.0 as usize)
            .and_then(|(_, d)| match d {
                axle_hir::HirTypeDef::Class { base, .. }
                | axle_hir::HirTypeDef::Exception { base, .. } => *base,
                _ => None,
            });
    }
    None
}

/// User-visible parameter types of the class's own ctor. Resolves
/// through the class's method table first — needed for generic
/// instantiations whose ctor was cloned per-`<T>` and is NOT
/// registered under the bare `Class::__ctor` key.
fn ctor_user_param_types_on(
    ctx: &LowerCtx,
    class_name: &str,
    class_id: TypeId,
) -> Option<Vec<HirType>> {
    // Two ctor-registry conventions live side-by-side:
    //   - User-declared ctors land under `CTOR_NAME` (`"__ctor"`)
    //     via `lower_class_members`.
    //   - Stdlib synthetic ctors land under
    //     `stdlib_naming::CTOR_METHOD_KEY` (`"new"`) via
    //     `stdlib_class::register::register_synthetic_ctor`.
    // Probe both so generic-class instantiations resolve regardless
    // of which path produced the original ctor.
    let table = ctx.naming.sigs.method_tables.get(&class_id);
    let entry = table
        .and_then(|m| m.get(axle_hir::naming::CTOR_NAME))
        .or_else(|| table.and_then(|m| m.get(axle_common::abi::stdlib_naming::CTOR_METHOD_KEY)))
        .and_then(|entries| entries.first());
    if let Some(entry) = entry {
        if let Some(func) = ctx.program.functions.get(entry.function.0 as usize) {
            return Some(func.params.iter().skip(1).map(|p| p.ty.clone()).collect());
        }
    }
    let ctor_name = naming::ctor_of(class_name);
    let fid = ctx.naming.ids.lookup_function(&ctor_name)?;
    let func = ctx.program.functions.get(fid.0 as usize)?;
    Some(func.params.iter().skip(1).map(|p| p.ty.clone()).collect())
}

/// Compare expected vs found arity at a call site. Emits E0006 and
/// returns `false` on mismatch so the caller can skip per-arg type
/// validation (which would only produce noise).
fn check_arity(ctx: &mut LowerCtx, expected: usize, found: usize, span: Span) -> bool {
    if expected == found {
        return true;
    }
    ctx.err(SemanticError::wrong_argument_count(expected, found, span));
    false
}

/// Per-argument assignability check, mirroring
/// `expr::calls::check_call_signature` but specialised for the
/// `new` site so the ctor's user-visible param list (no implicit
/// receiver) feeds the loop directly.
///
/// Mutates each arg with the same `wrap_implicit_widening` cast
/// that `check_call_signature` applies on regular call sites —
/// without this, an `i32` user arg landing in an `i64` ctor slot
/// would reach codegen un-widened and surface as a verify-time
/// "Call parameter type does not match function signature!".
fn check_arg_types(ctx: &mut LowerCtx, args: &mut [HirExpr], param_types: &[HirType]) {
    for (arg, pty) in args.iter_mut().zip(param_types.iter()) {
        // Primitive→trait coercion (§5.11.5) at the `new Class(args)` site —
        // a primitive ctor argument flowing into a trait-typed field box is
        // wrapped exactly as on a regular call (see `calls::trait_box`).
        if calls::try_box_coercion(ctx, arg, pty) {
            continue;
        }
        if !ctx.is_assignable_in(&arg.ty, pty, AssignContext::CallArgument) {
            ctx.err_argument_mismatch(&arg.ty, pty, arg.span);
            continue;
        }
        calls::wrap_implicit_widening(arg, pty);
    }
}
