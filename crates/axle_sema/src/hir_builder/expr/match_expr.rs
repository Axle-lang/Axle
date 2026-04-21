//! `match value { arm1, arm2, ... }` — match expression.
//!
//! The HIR's `HirMatchArm` still carries the AST `Pattern` verbatim
//! (see the `NOTE` on `HirMatchArm` in `axle_hir::expr`): there is
//! no `HirPattern` yet, so pattern matching semantics remain an
//! AST-level concern for now. We walk each arm's guard and body,
//! but leave the pattern untouched. The result type is taken from
//! the first arm's body (MVP).

use super::super::ctx::SemaCtx;
use super::convert_expression;
use crate::error::SemanticError;
use axle_ast::statement::MatchArm;
use axle_ast::Expression as AstExpression;
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirMatch, HirMatchArm, HirType};

pub fn check(
    ctx: &mut SemaCtx,
    value: &AstExpression,
    arms: &[MatchArm],
    span: Span,
) -> HirExpr {
    let scrutinee = convert_expression(ctx, value);
    let hir_arms: Vec<HirMatchArm> = arms
        .iter()
        .map(|arm| HirMatchArm {
            pattern: arm.pattern.clone(),
            guard: None,
            body: convert_expression(ctx, &arm.body),
            span: arm.span,
        })
        .collect();
    let ty = hir_arms
        .first()
        .map(|a| a.body.ty.clone())
        .unwrap_or(HirType::Unit);
    // All arm bodies must share a compatible type — the whole match
    // expression collapses to one slot, so mixing `42` and `"text"`
    // across arms is a hard error. Ported from legacy
    // pass2_resolution::expr_match.
    for arm in hir_arms.iter().skip(1) {
        if !arm_types_compatible(&arm.body.ty, &ty) {
            ctx.err(SemanticError::type_mismatch(
                format!(
                    "Match arms must share a type: first is {:?}, this arm is {:?}",
                    ty, arm.body.ty
                ),
                arm.span,
            ));
        }
    }
    ctx.make_expr(span, ty, HirExprKind::Match(HirMatch {
        scrutinee: Box::new(scrutinee),
        arms: hir_arms,
    }))
}

/// Exact match, numeric widening, or User↔User (inheritance
/// resolved downstream). Unit escapes because it usually signals
/// an already-errored branch.
fn arm_types_compatible(a: &HirType, b: &HirType) -> bool {
    if a == b {
        return true;
    }
    if a.is_numeric() && b.is_numeric() {
        return true;
    }
    matches!(
        (a, b),
        (HirType::User(_), HirType::User(_)) | (HirType::Unit, _) | (_, HirType::Unit)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::pattern::Pattern;
    use axle_ast::{Expression, ExpressionKind, NodeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i64) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn match_with_one_arm_takes_that_arm_type() {
        let mut ctx = SemaCtx::new();
        let scrut = int(1);
        let arm = MatchArm {
            pattern: Pattern::Wildcard,
            body: int(42),
            span: sp(),
        };
        let e = check(&mut ctx, &scrut, &[arm], sp());
        assert_eq!(e.ty, HirType::I32);
        let HirExprKind::Match(m) = e.kind else {
            panic!();
        };
        assert_eq!(m.arms.len(), 1);
    }

    #[test]
    fn match_with_zero_arms_defaults_to_unit() {
        let mut ctx = SemaCtx::new();
        let e = check(&mut ctx, &int(1), &[], sp());
        assert_eq!(e.ty, HirType::Unit);
    }
}
