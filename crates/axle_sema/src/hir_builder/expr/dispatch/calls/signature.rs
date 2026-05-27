//! Arity + arg-type checks for resolved call targets, plus the
//! implicit-widening cast wrapper for numeric arg/param mismatches.

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::{CastKind, FunctionId, HirCastExpr, HirExpr, HirExprKind, HirType};

/// Fixed signature table for non-variadic builtins. Variadic ones
/// (`print`, `println`) are accepted with any arg count/type here.
pub(super) fn check_builtin_signature(
    ctx: &mut LowerCtx,
    id: axle_hir::BuiltinId,
    args: &[HirExpr],
    span: Span,
) {
    use axle_hir::builtins::name_for;
    let name = match name_for(id) {
        Some(n) => n,
        None => return,
    };
    // Only the typed-variadic `__print` / `__println` builtins need a
    // bespoke arity / type check here — every other prelude entry
    // (`exit`, `sleep`, `now`, …) reaches dispatch through the
    // standard free-function path with a real stdlib signature.
    //
    // Format: (name, expected_params, variadic).
    let sig: (&[HirType], bool) = match name {
        "__print" | "__println" => (&[], true),
        _ => return,
    };
    let (params, variadic) = sig;
    if !variadic && params.len() != args.len() {
        ctx.err(SemanticError::wrong_argument_count(
            params.len(),
            args.len(),
            span,
        ));
        return;
    }
    for (arg, pty) in args.iter().zip(params.iter()) {
        if !ctx.is_assignable_in(&arg.ty, pty, AssignContext::CallArgument) {
            let exp = ctx.pretty_type(pty);
            let got = ctx.pretty_type(&arg.ty);
            ctx.err(SemanticError::builtin_arg_type_mismatch(
                name, &exp, &got, arg.span,
            ));
        }
    }
}

/// Validate a resolved top-level function call against the callee's
/// declared signature. Emits `E0006` for arity mismatches and `E0001`
/// for each argument whose type doesn't match its parameter slot.
/// The callee must already be lowered (`ctx.program.functions[fid]`
/// available). No-op for forward references.
pub(crate) fn check_call_signature(
    ctx: &mut LowerCtx,
    fid: FunctionId,
    args: &mut [HirExpr],
    call_span: Span,
) {
    check_call_signature_subst(ctx, fid, args, call_span, &[])
}

/// Like [`check_call_signature`] but applies a `TypeParam(i) →
/// subst[i]` substitution to every declared param type before the
/// assignability check. Used by method calls on generic class
/// instantiations — the receiver's `type_args` drive the
/// substitution so `ArrayList<i32>.add("foo")` is rejected as
/// `argument_type_mismatch: expected i32, got string` rather than
/// the meaningless `expected T0, got string`.
///
/// Passing an empty `subst` is equivalent to
/// [`check_call_signature`] — the function is the substitution-
/// aware base and the non-substituting form is a thin wrapper.
pub(super) fn check_call_signature_subst(
    ctx: &mut LowerCtx,
    fid: FunctionId,
    args: &mut [HirExpr],
    call_span: Span,
    subst: &[HirType],
) {
    let Some(func) = ctx.program.functions.get(fid.0 as usize) else {
        return;
    };
    let expected = func.params.len();
    let found = args.len();
    if expected != found {
        ctx.err(SemanticError::wrong_argument_count(
            expected, found, call_span,
        ));
        return;
    }
    // Clone the param types so we can release the immutable borrow on
    // `ctx.program` before emitting diagnostics via `ctx.err`.
    let raw_params: Vec<HirType> = func.params.iter().map(|p| p.ty.clone()).collect();
    let params: Vec<HirType> = if subst.is_empty() {
        raw_params
    } else {
        raw_params
            .iter()
            .map(|p| crate::hir_builder::stdlib_class::substitute(p, subst))
            .collect()
    };
    for (arg, pty) in args.iter_mut().zip(params.iter()) {
        if !ctx.is_assignable_in(&arg.ty, pty, AssignContext::CallArgument) {
            let exp = ctx.pretty_type(pty);
            let got = ctx.pretty_type(&arg.ty);
            ctx.err(SemanticError::argument_type_mismatch(&exp, &got, arg.span));
            continue;
        }
        // Sema accepts implicit numeric widening at call sites
        // (`i32 → i64`, `f32 → f64`, `i32 → f64`, …) but without
        // an HIR cast node, codegen passes the source-width LLVM
        // value into the target-width slot — which on x86_64
        // calling conventions leaves the high bits zero-filled.
        // Concretely: `m.getOrDefault("dan", -1)` would surface as
        // `4294967295` instead of `-1`. Wrap mismatched numeric
        // args in a [`HirExprKind::Cast`] so codegen emits the
        // matching `sext` / `fpext` / `sitofp` instruction.
        wrap_implicit_widening(arg, pty);
    }
}

/// If `arg.ty` and `pty` are different numeric types, replace `arg`
/// in place with a `Cast` HIR node carrying the appropriate
/// [`CastKind`]. No-op for matching types or non-numeric mismatches
/// (those are either irrelevant — pointer / class / etc. — or the
/// assignability check above already rejected them).
///
/// Public to the sema crate so the ctor (`expr::mem::allocation`),
/// `super(args)` (`stmt::misc::super_call`), and return-expression
/// widening pass (`hir_checks::return_widening`) can share the same
/// rewriter — without it, codegen would need redundant width
/// backstops at each of those boundaries.
pub(crate) fn wrap_implicit_widening(arg: &mut HirExpr, pty: &HirType) {
    use HirType::*;
    if arg.ty == *pty {
        return;
    }
    let kind = match (&arg.ty, pty) {
        (I8 | I16 | I32 | I64, I8 | I16 | I32 | I64) => {
            // The assignability check has already accepted this pair.
            // Narrowing at a call boundary is a pre-existing sema
            // policy; emit an `IntTruncation` so codegen does a
            // single `trunc` instead of bit-punning the value.
            if numeric_width(&arg.ty) < numeric_width(pty) {
                CastKind::IntWidening
            } else {
                CastKind::IntTruncation
            }
        }
        (F32, F64) => CastKind::FloatWidening,
        (I8 | I16 | I32 | I64, F32 | F64) => CastKind::IntToFloat,
        (F32 | F64, I8 | I16 | I32 | I64) => CastKind::FloatToInt,
        // `f64 → f32` has no dedicated `CastKind` variant. Sema
        // accepts it as assignable at call sites; codegen still
        // produces the wrong value (pre-existing, out of scope here).
        _ => return,
    };
    // Replace `*arg` with a Cast wrapping the original. Pass through
    // a transient `Error` placeholder via `std::mem::replace` so the
    // inner HirExpr moves into the boxed `expr` slot without cloning.
    let placeholder = HirExpr::error(arg.id, arg.span, arg.ty.clone());
    let inner = std::mem::replace(arg, placeholder);
    let span = inner.span;
    let id = inner.id;
    *arg = HirExpr {
        id,
        span,
        ty: pty.clone(),
        kind: HirExprKind::Cast(HirCastExpr {
            expr: Box::new(inner),
            to: pty.clone(),
            kind,
        }),
    };
}

fn numeric_width(ty: &HirType) -> u8 {
    use HirType::*;
    match ty {
        I8 => 1,
        I16 => 2,
        I32 | F32 => 4,
        I64 | F64 => 8,
        _ => 0,
    }
}
