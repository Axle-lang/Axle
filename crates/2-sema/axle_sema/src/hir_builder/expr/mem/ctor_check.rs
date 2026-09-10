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

use axle_common::abi::stdlib_naming;
use axle_diagnostics::Span;
use axle_hir::{naming, FunctionId, HirExpr, HirType, TypeId};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls;
use crate::hir_builder::expr::leaves::literals;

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
    // `base_chain` rather than a hand-rolled walk: a cyclic hierarchy is
    // diagnosed by E0032 but the `base` link is **not** cut, and lowering runs
    // over the program anyway — so an unbounded probe here hangs the compiler
    // instead of reporting anything. The chain is capped at
    // `MAX_INHERITANCE_DEPTH` and resolves each parent through a bounds-checked
    // lookup, which ends it on a stray id rather than panicking.
    //
    // `skip(1)` because the chain starts at `class_id` itself and the question
    // is what the *ancestors* declare: a class with its own ctor never reaches
    // this path.
    for ancestor in ctx.program.all_ancestors(class_id)? {
        if let Some(entry) = ctx
            .naming
            .sigs
            .method_tables
            .get(&ancestor)
            .and_then(|t| t.get(naming::CTOR_NAME))
            .and_then(|v| v.first())
        {
            let func = ctx.program.functions.get(entry.function.0 as usize)?;
            return Some(func.params.iter().skip(1).map(|p| p.ty.clone()).collect());
        }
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
    let fid = ctor_function_id(ctx, class_name, class_id)?;
    let func = ctx.program.functions.get(fid.0 as usize)?;
    Some(func.params.iter().skip(1).map(|p| p.ty.clone()).collect())
}

/// The class's own constructor, as a `FunctionId`.
///
/// One resolution for every question asked about a ctor's signature — its
/// parameter types here, its parameter *names* at the allocation site where an
/// argument label is checked. Two lookups would be two chances to disagree
/// about which constructor a `new Foo(…)` runs.
pub(super) fn ctor_function_id(
    ctx: &LowerCtx,
    class_name: &str,
    class_id: TypeId,
) -> Option<FunctionId> {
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
        .and_then(|m| m.get(naming::CTOR_NAME))
        .or_else(|| table.and_then(|m| m.get(stdlib_naming::CTOR_METHOD_KEY)))
        .and_then(|entries| entries.first());
    if let Some(entry) = entry {
        if ctx
            .program
            .functions
            .get(entry.function.0 as usize)
            .is_some()
        {
            return Some(entry.function);
        }
    }
    ctx.naming.ids.lookup_function(&naming::ctor_of(class_name))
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

/// Per-argument coercion at the `new Class(args)` site. Routes through
/// the single per-argument boundary [`calls::coerce_call_args`] the
/// regular call sites use, feeding the ctor's user-visible param list (no
/// implicit receiver) directly, so the `new` path applies the exact same
/// sequence — primitive→trait boxing (§5.11.5), assignability (E0001),
/// implicit numeric widening, and nullable materialisation — and cannot
/// drift from it. Two coercions this uniformity guarantees:
///
/// * an `i32` user arg landing in an `i64` ctor slot is widened, so it
///   does not reach codegen un-widened and trip a verify-time "Call
///   parameter type does not match function signature!";
/// * a bare value flowing into a `T | null` ctor slot is wrapped in the
///   tagged `{ i1, T }` nullable representation the parameter expects —
///   without it the slot would receive a raw scalar (a silent miscompile).
fn check_arg_types(ctx: &mut LowerCtx, args: &mut [HirExpr], param_types: &[HirType]) {
    calls::coerce_call_args(ctx, param_types, args);
}
