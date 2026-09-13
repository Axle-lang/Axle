//! Argument names — `Texture::checker(size: 128, cells: 8)`.
//!
//! # Pipeline role
//!
//! The parser wraps a written label in [`ExpressionKind::NamedArg`]; this
//! module is where it is checked and dropped, because here is the first point
//! at which the callee's declared parameters are known. Nothing downstream
//! sees a label: the HIR argument list is positional, exactly as it is for a
//! call written without them.
//!
//! # A name labels its position; it does not move the value
//!
//! `f(b: 1, a: 2)` is **rejected**, not reordered. The two gains the label is
//! worth — the call site says what each value is, and a swapped pair becomes a
//! compile error instead of a runtime bug — are both had without reordering.
//! Reordering adds convenience and one semantic question: arguments evaluate
//! left to right as written, so permuting the lowered list changes that order,
//! observably as soon as an argument calls something. Answering it properly
//! means binding each argument to a temporary in source order and calling with
//! the temporaries. That is a different change; refusing here keeps this one
//! honest, and `compile_fail/functions/named_argument_out_of_order` is the
//! sample that will have to change the day reordering lands.
//!
//! # Two shapes, because callees resolve at two different moments
//!
//! A free function is resolved from its name before its arguments are lowered,
//! so [`strip`] can check and remove the labels in one pass. A method is
//! resolved by *overload*, which needs the argument types — so its labels are
//! taken off first ([`split`]) and checked once the callee is known
//! ([`check`]). Both end at the same place.
//!
//! # Entry / exit invariants
//!
//! Entry: the AST argument list, and the callee's parameter names in
//! declaration order. Exit: an unlabelled argument list, with a diagnostic for
//! every label that did not match the parameter it was written in front of. A
//! call path that does **not** come through here leaves the wrapper in place,
//! and the general expression lowering refuses it (E0745) — a label is never
//! silently ignored.

use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_diagnostics::Span;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// One argument's label, or `None` where it was written positionally.
pub(crate) type Label = Option<(String, Span)>;

/// `true` when any argument carries a label, so a caller can skip the whole
/// check for the overwhelmingly common positional call.
pub(crate) fn any_named(args: &[AstExpression]) -> bool {
    args.iter()
        .any(|a| matches!(a.kind, ExpressionKind::NamedArg { .. }))
}

/// Take the labels off, keeping them by position. `None` when there were none,
/// so a positional call pays nothing.
///
/// The values are cloned rather than borrowed so every consumer keeps taking
/// `&[AstExpression]`; the clone is one expression per argument and happens
/// only on a call that used labels.
pub(crate) fn split(args: &[AstExpression]) -> Option<(Vec<AstExpression>, Vec<Label>)> {
    if !any_named(args) {
        return None;
    }
    Some(
        args.iter()
            .map(|arg| match &arg.kind {
                ExpressionKind::NamedArg {
                    name,
                    name_span,
                    value,
                } => ((**value).clone(), Some((name.clone(), *name_span))),
                _ => (arg.clone(), None),
            })
            .unzip(),
    )
}

/// Check each label against the parameter at its own position.
///
/// `callee` names the function in the "no parameter called that" diagnostic.
/// `params` is the callee's parameter list in declaration order, including an
/// implicit receiver when it has one; `skip` is how many of its leading entries
/// the written arguments do not correspond to (1 for a method's `self`, 0 for a
/// free function). A call with more arguments than parameters is left to the
/// arity check: a label past the end reports as unknown, which is the more
/// useful of the two things wrong with it.
pub(crate) fn check(
    ctx: &mut LowerCtx,
    callee: &str,
    params: &[String],
    skip: usize,
    labels: &[Label],
) {
    let declared = params.get(skip..).unwrap_or_default();
    for (i, label) in labels.iter().enumerate() {
        let Some((name, name_span)) = label else {
            continue;
        };
        match declared.get(i) {
            Some(expected) if expected == name => {}
            Some(expected) if declared.iter().any(|p| p == name) => {
                // The name is a real parameter, just not this one. Naming both
                // ends is what makes the message actionable: the reader learns
                // which slot they are in AND which one they meant, so the fix
                // is a reorder rather than a hunt through the declaration.
                ctx.err(SemanticError::argument_name_mismatch(
                    i + 1,
                    name,
                    expected,
                    *name_span,
                ));
            }
            Some(_) | None => {
                ctx.err(SemanticError::argument_name_unknown(
                    name, callee, *name_span,
                ));
            }
        }
    }
}

/// [`split`] then [`check`], for a callee already resolved when its arguments
/// are still AST — the free-function and constructor shape.
pub(crate) fn strip(
    ctx: &mut LowerCtx,
    callee: &str,
    params: &[String],
    args: &[AstExpression],
) -> Option<Vec<AstExpression>> {
    let (values, labels) = split(args)?;
    check(ctx, callee, params, 0, &labels);
    Some(values)
}

/// The declared parameter names of a resolved function, in order. Includes the
/// implicit receiver for a method, which is why [`check`] takes a `skip`.
pub(crate) fn param_names_of(ctx: &LowerCtx, fid: axle_hir::FunctionId) -> Vec<String> {
    ctx.program
        .functions
        .get(fid.0 as usize)
        .map(|f| f.params.iter().map(|p| p.name.clone()).collect())
        .unwrap_or_default()
}
