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
//!
//! A scrutinee that is **still abstract** after the substitution is not a
//! rejection: an instantiation can itself be a template (a generic free
//! function specialised on a generic class's own parameter, a class
//! instantiated inside another's body), and the switch is then decided by
//! the instantiation that makes it concrete. The node is left in place for
//! that later fold rather than reported non-exhaustive.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirMatchTypePattern};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use super::contains_type_param;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// A `match type` resolution that fails at a generic instantiation. The
/// fold has no access to the diagnostic sink, so it records the failure;
/// the caller (`method_clone::substitute_body_types`, which holds `ctx`)
/// drains it into `ctx.err`.
pub(super) enum MatchTypeInstFailure {
    /// The instantiation selected an `unsupported "msg"` arm.
    Unsupported { msg: String, span: Span },
    /// No arm matched the now-concrete scrutinee and there was no `_`.
    NonExhaustive { scrutinee: HirType, span: Span },
}

/// Drain the `match type` instantiation failures recorded by [`FoldMatchTypes`]
/// into `ctx`'s diagnostic sink — the fan-out shared by every
/// generic-instantiation caller (method clone, free-fn specialisation), so a
/// rejected `unsupported` arm or a non-exhaustive switch surfaces the same
/// diagnostic wherever it is instantiated.
pub(super) fn emit_match_type_failures(ctx: &mut LowerCtx, failures: Vec<MatchTypeInstFailure>) {
    for failure in failures {
        match failure {
            MatchTypeInstFailure::Unsupported { msg, span } => {
                ctx.err(SemanticError::match_type_unsupported(&msg, span));
            }
            MatchTypeInstFailure::NonExhaustive { scrutinee, span } => {
                let pretty = ctx.pretty_type(&scrutinee);
                ctx.err(SemanticError::match_not_exhaustive(&pretty, span));
            }
        }
    }
}

/// Prepass over a body that collapses every now-concrete `match type` node
/// to its chosen arm, in place. Runs BEFORE the id/type rewrite
/// ([`super::body_subst::BodySubstituter::run`]), which then substitutes
/// the spliced arm bodies — equivalent to the previous interleaved fold,
/// since the fold is non-mutating except the splice and is top-down either
/// way. `rewrite_ty` is the substituter's type map (used only to pick the
/// arm); failures accumulate into `failures`.
pub(super) struct FoldMatchTypes<'a> {
    pub(super) rewrite_ty: &'a dyn Fn(&HirType) -> HirType,
    pub(super) failures: &'a mut Vec<MatchTypeInstFailure>,
}

impl HirVisitMut for FoldMatchTypes<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        fold(self.rewrite_ty, self.failures, expr);
        walk_hir_expr_mut(self, expr);
    }
}

/// Collapse a now-concrete `match type` node in `expr` to its chosen arm,
/// in place, looping so a nested `match type` arm folds in the same pass.
/// On a selected `unsupported` arm or a non-exhaustive switch, push a
/// [`MatchTypeInstFailure`] and stop (the node is left for the id/type
/// rewrite, but sema will error before codegen). A scrutinee left abstract
/// by the substitution is deferred, not reported: no `Exact` arm can name
/// an abstract type, so "no arm matched" is not a verdict yet.
fn fold(
    rewrite_ty: &dyn Fn(&HirType) -> HirType,
    failures: &mut Vec<MatchTypeInstFailure>,
    expr: &mut HirExpr,
) {
    loop {
        // One arm choice, computed under an immutable borrow of `expr` so the
        // mutating actions below run after it.
        enum Pick {
            Body(HirExpr),
            Unsupported(String, Span),
            NoMatch(HirType, Span),
        }
        let pick = {
            let HirExprKind::MatchType(mt) = &expr.kind else {
                break;
            };
            let scrut = rewrite_ty(&mt.scrutinee_ty);
            let arm = mt
                .arms
                .iter()
                .find(|arm| match &arm.pattern {
                    HirMatchTypePattern::Exact(p) => rewrite_ty(p) == scrut,
                    HirMatchTypePattern::AnyOf(ps) => ps.iter().any(|p| rewrite_ty(p) == scrut),
                    HirMatchTypePattern::Wildcard => false,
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
                None if contains_type_param(&scrut) => break,
                None => Pick::NoMatch(scrut, expr.span),
            }
        };
        match pick {
            Pick::Body(body) => *expr = body,
            Pick::Unsupported(msg, span) => {
                failures.push(MatchTypeInstFailure::Unsupported { msg, span });
                break;
            }
            Pick::NoMatch(scrutinee, span) => {
                failures.push(MatchTypeInstFailure::NonExhaustive { scrutinee, span });
                break;
            }
        }
    }
}
