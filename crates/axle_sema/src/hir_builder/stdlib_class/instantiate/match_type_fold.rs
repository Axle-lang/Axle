//! `match type` resolution during generic-class instantiation.
//!
//! Once a class's type arguments are concrete, a `match type T` in a method
//! body must collapse to a single arm. This runs that fold for the
//! [`BodySubstituter`] walk: it splices the chosen arm's body in place
//! (looping so a nested `match type` arm collapses in the same step) and
//! records any rejection — a selected `unsupported "msg"` arm, or a
//! non-exhaustive switch — as a [`MatchTypeInstFailure`] for the caller to
//! raise in sema. Keeping the rejection in sema means no residual
//! `HirExprKind::MatchType` ever reaches codegen (CONV-001).

use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirMatchTypePattern, HirType};

use super::body_subst::BodySubstituter;

/// A `match type` resolution that fails at a generic instantiation. The
/// substituter has no access to the diagnostic sink, so it records the
/// failure; the caller (`method_clone::substitute_body_types`, which holds
/// `ctx`) drains it into `ctx.err`.
pub(super) enum MatchTypeInstFailure {
    /// The instantiation selected an `unsupported "msg"` arm.
    Unsupported { msg: String, span: Span },
    /// No arm matched the now-concrete scrutinee and there was no `_`.
    NonExhaustive { scrutinee: HirType, span: Span },
}

/// Collapse a now-concrete `match type` node in `expr` to its chosen arm,
/// in place, looping so a nested `match type` arm folds in the same pass.
/// On a selected `unsupported` arm or a non-exhaustive switch, push a
/// [`MatchTypeInstFailure`] onto the substituter and stop (the node is left
/// for the id/type rewrite, but sema will error before codegen).
pub(super) fn fold(subst: &mut BodySubstituter, expr: &mut HirExpr) {
    loop {
        // One arm choice, computed under an immutable borrow of `expr` so the
        // mutating actions below run after it (no overlap with `subst.failures`).
        enum Pick {
            Body(HirExpr),
            Unsupported(String, Span),
            NoMatch(HirType, Span),
        }
        let pick = {
            let HirExprKind::MatchType(mt) = &expr.kind else {
                break;
            };
            let scrut = subst.rewrite_ty(&mt.scrutinee_ty);
            let arm = mt
                .arms
                .iter()
                .find(|arm| {
                    matches!(&arm.pattern, HirMatchTypePattern::Exact(p)
                        if subst.rewrite_ty(p) == scrut)
                })
                .or_else(|| {
                    mt.arms
                        .iter()
                        .find(|arm| matches!(arm.pattern, HirMatchTypePattern::Wildcard))
                });
            match arm {
                Some(a) => match &a.unsupported {
                    Some(msg) => Pick::Unsupported(msg.clone(), expr.span),
                    None => Pick::Body(a.body.clone()),
                },
                None => Pick::NoMatch(scrut, expr.span),
            }
        };
        match pick {
            Pick::Body(body) => *expr = body,
            Pick::Unsupported(msg, span) => {
                subst
                    .failures
                    .push(MatchTypeInstFailure::Unsupported { msg, span });
                break;
            }
            Pick::NoMatch(scrutinee, span) => {
                subst
                    .failures
                    .push(MatchTypeInstFailure::NonExhaustive { scrutinee, span });
                break;
            }
        }
    }
}
