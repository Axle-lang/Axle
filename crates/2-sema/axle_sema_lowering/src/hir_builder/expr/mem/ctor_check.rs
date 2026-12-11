//! Constructor-signature validation for `new Class(args)` /
//! `Shared<Class>(args)` / compiler-inserted arena allocations.
//!
//! Entry point: [`check_ctor_signature_on`]. A class may declare several
//! constructors; this module owns the **one** resolution that decides which one
//! a `new Class(args)` runs — by arity, then by argument types — and stamps it
//! on the allocation node so codegen calls that one rather than re-selecting by
//! class. When the class declares none of its own, the nearest ancestor's set is
//! resolved the same way (the rule codegen's `read::class::site_constructor`
//! applies to a site sema left unstamped).
//!
//! Exit invariant: the HIR args match the resolved ctor's LLVM signature, so
//! the emitted call passes module verification, and the node carries the
//! resolved [`FunctionId`].

use axle_common::abi::stdlib_naming;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::{self, resolution};
use crate::hir_builder::expr::leaves::literals;
use crate::hir_builder::expr::mem::value_gestures;

/// Which constructor a call resolves to.
///
/// The `ArityMismatch` / `NoMatch` / `Ambiguous` arms name one representative
/// candidate so the caller has a signature to report against — the first in
/// declaration order for the two miss shapes, the full set for the ambiguity.
pub(in crate::hir_builder) enum CtorChoice {
    /// Exactly one candidate accepts the arguments.
    Unique(FunctionId),
    /// No candidate takes this many arguments. The payload is a representative
    /// whose arity the diagnostic reports.
    ArityMismatch(FunctionId),
    /// A candidate takes this many arguments but none accepts their types. The
    /// payload is the first such candidate, against which the per-argument
    /// diagnostics are raised.
    NoMatch(FunctionId),
    /// Several candidates accept the arguments — the call is ambiguous, and the
    /// payload is every one of them.
    Ambiguous(Vec<FunctionId>),
}

/// Validate `new Class(args)` against the class's constructor set and return the
/// constructor the site runs, to be stamped on the allocation node.
///
/// The constructor lives as a top-level `HirFunction` named `Class::__ctor` (the
/// first) or with an index suffix (later ones) after synthesis. Its first
/// parameter is the receiver `self`, which `new Class(…)` supplies implicitly —
/// user args compare against `params[1..]`. `None` when neither the class nor
/// any ancestor registers a constructor (the parameterless-default case).
pub(super) fn check_ctor_signature_on(
    ctx: &mut LowerCtx,
    class_name: &str,
    class_id: TypeId,
    args: &mut Vec<HirExpr>,
    span: Span,
) -> Option<FunctionId> {
    let mut candidates = own_ctor_candidates(ctx, class_id);
    let inherited = candidates.is_empty();
    if inherited {
        candidates = inherited_ctor_candidates(ctx, class_id);
        if candidates.is_empty() {
            return None;
        }

        // A site one trailing `string` short — `Boom()` on an exception subclass
        // inheriting `Exception::__ctor(self, message)` — gets the class name.
        maybe_append_default_message(ctx, class_name, &candidates, args, span);
    }

    let arg_types = arg_types_of(args);
    match choose_ctor(ctx, &candidates, &arg_types) {
        CtorChoice::Unique(fid) => {
            validate_against(ctx, fid, args, span);
            Some(fid)
        }
        CtorChoice::NoMatch(rep) => {
            // Arity is right, types are not: report each mismatch against the
            // representative so the user sees *why*, not a bare count.
            validate_against(ctx, rep, args, span);
            Some(rep)
        }
        CtorChoice::ArityMismatch(rep) => {
            if let Some(expected) = user_arity(ctx, rep) {
                ctx.err(SemanticError::wrong_argument_count(
                    expected,
                    args.len(),
                    span,
                ));
            }
            Some(rep)
        }
        CtorChoice::Ambiguous(fids) => {
            let rendered = render_candidates(ctx, class_id, &fids);
            ctx.err(SemanticError::ambiguous_constructor(
                class_name, &rendered, span,
            ));

            // No constructor is stamped: the program is rejected, and a site
            // with no answer must not silently run one of the candidates.
            None
        }
    }
}

/// The constructor to check argument labels against for `new Class(args)`
/// written with labels, or `None` when the arity does not uniquely select one.
///
/// Labels are stripped before the arguments are lowered (their types decide
/// overload resolution), so this resolves by *arity* alone — and refuses when
/// two constructors share it, leaving the labels to the general expression
/// lowering rather than checking them against an arbitrary one.
pub(super) fn ctor_for_named_args(
    ctx: &LowerCtx,
    class_name: &str,
    class_id: TypeId,
    arity: usize,
) -> Option<FunctionId> {
    let mut candidates = own_ctor_candidates(ctx, class_id);
    if candidates.is_empty() {
        candidates = inherited_ctor_candidates(ctx, class_id);
    }
    if candidates.is_empty() {
        return ctx.naming.ids.lookup_function(&naming::ctor_of(class_name));
    }
    let matching: Vec<FunctionId> = candidates
        .into_iter()
        .filter(|f| user_arity(ctx, *f) == Some(arity))
        .collect();
    match matching.as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

/// Resolve the constructor an argument list selects from `candidates` — the
/// class's constructor set, or the base chain's for a `super(…)` site.
///
/// Arity first, then argument types: a candidate whose every parameter accepts
/// the corresponding argument. Exactly one is a resolution, none is a miss,
/// several is an ambiguity — decided here and nowhere else, so two callers can
/// never disagree about which constructor a call runs.
///
/// `candidates` must be non-empty; the caller establishes that.
pub(in crate::hir_builder) fn choose_ctor(
    ctx: &LowerCtx,
    candidates: &[FunctionId],
    arg_types: &[HirType],
) -> CtorChoice {
    let arity_ok: Vec<FunctionId> = candidates
        .iter()
        .copied()
        .filter(|f| user_arity(ctx, *f) == Some(arg_types.len()))
        .collect();
    if arity_ok.is_empty() {
        // Non-empty by the caller's contract, so `[0]` is a real candidate —
        // never a sentinel id.
        return CtorChoice::ArityMismatch(candidates[0]);
    }
    let matching: Vec<FunctionId> = arity_ok
        .iter()
        .copied()
        .filter(|f| args_assignable(ctx, *f, arg_types))
        .collect();
    match matching.len() {
        0 => CtorChoice::NoMatch(arity_ok[0]),
        1 => CtorChoice::Unique(matching[0]),
        _ => CtorChoice::Ambiguous(matching),
    }
}

/// The class's own constructors, in declaration order. `None` on the class
/// when it declares none of its own is not this function's question — the walk
/// moves to the ancestors.
///
/// Exposed to `super(…)`'s resolution so the base-chain walk and the `new`
/// site gather candidates the same way.
pub(in crate::hir_builder) fn ctor_candidates_of(
    ctx: &LowerCtx,
    class_id: TypeId,
) -> Vec<FunctionId> {
    own_ctor_candidates(ctx, class_id)
}

fn own_ctor_candidates(ctx: &LowerCtx, class_id: TypeId) -> Vec<FunctionId> {
    let Some(table) = ctx.naming.sigs.method_tables.get(&class_id) else {
        return Vec::new();
    };
    // Two ctor-registry conventions coexist: user ctors land under `CTOR_NAME`
    // (`"__ctor"`), stdlib synthetic ones under `CTOR_METHOD_KEY` (`"new"`).
    // A class uses one or the other, never both.
    let entries = table
        .get(naming::CTOR_NAME)
        .or_else(|| table.get(stdlib_naming::CTOR_METHOD_KEY));
    let Some(entries) = entries else {
        return Vec::new();
    };
    entries
        .iter()
        .map(|e| e.function)
        .filter(|f| ctx.program.functions.get(f.0 as usize).is_some())
        .collect()
}

/// The nearest ancestor's constructor set — the constructors `new Class(args)`
/// resolves against when the class declares none of its own. Follows the same
/// base-chain rule as codegen's `read::class::site_constructor`.
fn inherited_ctor_candidates(ctx: &LowerCtx, class_id: TypeId) -> Vec<FunctionId> {
    // `all_ancestors` rather than a hand-rolled walk: a cyclic hierarchy earns
    // E0032 but the `base` link is not cut and lowering still runs, so an
    // unbounded probe would hang — the chain is capped and each parent resolved
    // through a bounds-checked lookup.
    let Some(ancestors) = ctx.program.all_ancestors(class_id) else {
        return Vec::new();
    };
    for ancestor in ancestors {
        let candidates = own_ctor_candidates(ctx, ancestor);
        if !candidates.is_empty() {
            return candidates;
        }
    }
    Vec::new()
}

/// Push the class-name string when the call is one argument short of the
/// representative ctor's trailing `string` parameter (`Boom()` for an exception
/// subclass whose only inherited slot is `Exception::__ctor(self, message)`).
fn maybe_append_default_message(
    ctx: &mut LowerCtx,
    class_name: &str,
    candidates: &[FunctionId],
    args: &mut Vec<HirExpr>,
    span: Span,
) {
    let Some(rep) = candidates.first().copied() else {
        return;
    };
    let Some(params) = user_param_types(ctx, rep) else {
        return;
    };
    if args.len() + 1 == params.len() && params.last() == Some(&HirType::String) {
        args.push(literals::string_literal(ctx, class_name, span));
    }
}

/// Check arity and per-argument assignability against one resolved ctor, then
/// apply the same implicit widening a regular call site gets.
fn validate_against(ctx: &mut LowerCtx, fid: FunctionId, args: &mut [HirExpr], span: Span) {
    let Some(params) = user_param_types(ctx, fid) else {
        return;
    };
    if params.len() != args.len() {
        ctx.err(SemanticError::wrong_argument_count(
            params.len(),
            args.len(),
            span,
        ));
        return;
    }
    check_arg_types(ctx, args, &params);
    value_gestures::check_arguments(ctx, fid, args);
}

/// Whether every argument is assignable to the corresponding ctor parameter.
fn args_assignable(ctx: &LowerCtx, fid: FunctionId, arg_types: &[HirType]) -> bool {
    let Some(params) = user_param_types(ctx, fid) else {
        return false;
    };
    params.len() == arg_types.len()
        && arg_types
            .iter()
            .zip(params.iter())
            .all(|(arg, param)| resolution::arg_compatibility(ctx, param, arg).is_some())
}

/// User-visible parameter types of a ctor (its params minus the receiver).
fn user_param_types(ctx: &LowerCtx, fid: FunctionId) -> Option<Vec<HirType>> {
    let func = ctx.program.functions.get(fid.0 as usize)?;
    Some(func.params.iter().skip(1).map(|p| p.ty.clone()).collect())
}

/// How many arguments a call to `fid` writes — its params minus the receiver.
fn user_arity(ctx: &LowerCtx, fid: FunctionId) -> Option<usize> {
    let func = ctx.program.functions.get(fid.0 as usize)?;
    Some(func.params.len().saturating_sub(1))
}

fn arg_types_of(args: &[HirExpr]) -> Vec<HirType> {
    args.iter().map(|a| a.ty.clone()).collect()
}

/// Render the ambiguous candidates as `C(i32), C(i64)` for the diagnostic.
pub(in crate::hir_builder) fn render_candidates(
    ctx: &LowerCtx,
    class_id: TypeId,
    fids: &[FunctionId],
) -> String {
    let name = ctx.pretty_type(&HirType::User(class_id));
    fids.iter()
        .map(|f| {
            let params = user_param_types(ctx, *f)
                .map(|ps| {
                    ps.iter()
                        .map(|p| ctx.pretty_type(p))
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            format!("{name}({params})")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Per-argument coercion at the `new Class(args)` site. Routes through
/// the single per-argument boundary [`calls::coerce_call_args`] the
/// regular call sites use, feeding the resolved ctor's user-visible param list
/// (no implicit receiver) directly, so the `new` path applies the exact same
/// sequence — primitive→trait boxing, assignability (E0001),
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
    calls::coerce_call_args(
        ctx,
        param_types,
        args,
        calls::signature::LeadingReceiver::Absent,
    );
}
