//! `match value { arm1, arm2, ... }` — match expression.
//!
//! The HIR's `HirMatchArm` still carries the AST `Pattern` verbatim
//! (see the `NOTE` on `HirMatchArm` in `axle_hir::expr`): there is
//! no `HirPattern` yet, so pattern matching semantics remain an
//! AST-level concern for now. We walk each arm's guard and body,
//! but leave the pattern untouched. The result type is taken from
//! the first arm's body (MVP).

use super::super::ctx::SemaCtx;
use super::super::scope::{Symbol, SymbolKind};
use super::convert_expression;
use crate::assignability::AssignContext;
use crate::error::SemanticError;
use axle_ast::expression::ExpressionKind as AstKind;
use axle_ast::pattern::Pattern as AstPattern;
use axle_ast::statement::MatchArm;
use axle_ast::Expression as AstExpression;
use axle_ast::Mutability;
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirLocal, HirMatch, HirMatchArm, HirPattern, HirType};

/// Convert an AST pattern to a HIR pattern. Shapes that codegen does
/// not yet lower surface as [`HirPattern::Unsupported`] so the codegen
/// side can emit `CodegenError::Unsupported` instead of silently
/// matching `false` (BUG-CG-19).
///
/// `Binding(name)` allocates a fresh `LocalId` bound to the scrutinee
/// type and pushes it into the current scope + `current_locals` so the
/// arm body resolves references to it (audit §3.9 / prerequisite for
/// BUG-CG-27). Callers should `scope.push()` before and `scope.pop()`
/// after converting an arm so bindings stay local to the arm body.
fn convert_pattern(
    ctx: &mut SemaCtx,
    p: &AstPattern,
    scrutinee_ty: &HirType,
    span: Span,
) -> HirPattern {
    match p {
        AstPattern::Wildcard => HirPattern::Wildcard,
        AstPattern::Binding(name) => {
            let local = ctx.alloc_local_id();
            ctx.scope.declare(
                name.clone(),
                Symbol {
                    kind: SymbolKind::Local(local),
                    ty: scrutinee_ty.clone(),
                    mutability: Mutability::Mutable,
                },
            );
            ctx.current_locals.push(HirLocal {
                id: local,
                name: name.clone(),
                ty: scrutinee_ty.clone(),
                span,
            });
            HirPattern::Binding(local)
        }
        AstPattern::Literal(expr) => match &expr.kind {
            AstKind::IntLiteral(n) => HirPattern::IntLiteral(*n),
            AstKind::BoolLiteral(b) => HirPattern::BoolLiteral(*b),
            AstKind::CharLiteral(c) => HirPattern::CharLiteral(*c),
            AstKind::FloatLiteral(_) => HirPattern::Unsupported("float literal pattern"),
            AstKind::StringLiteral(_) => HirPattern::Unsupported("string literal pattern"),
            _ => HirPattern::Unsupported("non-literal expression in pattern position"),
        },
        AstPattern::Variant { .. } => HirPattern::Unsupported("variant destructuring pattern"),
        AstPattern::Or(_) => HirPattern::Unsupported("or-pattern (`|`)"),
        AstPattern::Range { .. } => HirPattern::Unsupported("range pattern"),
    }
}

pub fn check(
    ctx: &mut SemaCtx,
    value: &AstExpression,
    arms: &[MatchArm],
    span: Span,
) -> HirExpr {
    let scrutinee = convert_expression(ctx, value);
    // Audit D6 / BUG-SEMA-12 verdict: `axle_ast::statement::MatchArm`
    // has no `guard` field (grep confirmed — only `pattern`, `body`,
    // `span`), so the hardcoded `guard: None` below is not dropping
    // user-supplied guards; it's the only shape the AST can produce.
    // When the parser grows `match x { 0 if cond => … }` support,
    // lift the AST `Option<Expression>` through here, lower it, and
    // type-check as `HirType::Bool`.
    let scrutinee_ty = scrutinee.ty.clone();
    let hir_arms: Vec<HirMatchArm> = arms
        .iter()
        .map(|arm| {
            // Each arm owns its scope so a `Binding` pattern from one
            // arm doesn't leak into the next.
            ctx.scope.push();
            let pattern = convert_pattern(ctx, &arm.pattern, &scrutinee_ty, arm.span);
            let body = convert_expression(ctx, &arm.body);
            ctx.scope.pop();
            HirMatchArm {
                pattern,
                guard: None,
                body,
                span: arm.span,
            }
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
        if !ctx.is_assignable_in(&arm.body.ty, &ty, AssignContext::MatchArm) {
            let first = ctx.pretty_type(&ty);
            let this = ctx.pretty_type(&arm.body.ty);
            ctx.err(SemanticError::match_arm_mismatch(&first, &this, arm.span));
        }
    }
    ctx.make_expr(span, ty, HirExprKind::Match(HirMatch {
        scrutinee: Box::new(scrutinee),
        arms: hir_arms,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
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
            pattern: AstPattern::Wildcard,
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

    #[test]
    fn converts_wildcard_and_binding() {
        let mut ctx = SemaCtx::new();
        assert_eq!(
            convert_pattern(&mut ctx, &AstPattern::Wildcard, &HirType::I32, sp()),
            HirPattern::Wildcard
        );
        // Binding allocates a LocalId and registers a HirLocal.
        let before = ctx.current_locals.len();
        let pat = convert_pattern(&mut ctx, &AstPattern::Binding("x".into()), &HirType::I32, sp());
        assert!(matches!(pat, HirPattern::Binding(_)));
        assert_eq!(ctx.current_locals.len(), before + 1);
    }

    #[test]
    fn converts_int_bool_char_literal_patterns() {
        let mut ctx = SemaCtx::new();
        let sp0 = Span::new(0, 1);
        let e = |k| Expression::new(k, sp0, NodeId::new(0));
        assert_eq!(
            convert_pattern(
                &mut ctx,
                &AstPattern::Literal(e(ExpressionKind::IntLiteral(42))),
                &HirType::I32,
                sp0,
            ),
            HirPattern::IntLiteral(42)
        );
        assert_eq!(
            convert_pattern(
                &mut ctx,
                &AstPattern::Literal(e(ExpressionKind::BoolLiteral(true))),
                &HirType::Bool,
                sp0,
            ),
            HirPattern::BoolLiteral(true)
        );
        assert_eq!(
            convert_pattern(
                &mut ctx,
                &AstPattern::Literal(e(ExpressionKind::CharLiteral('x'))),
                &HirType::Char,
                sp0,
            ),
            HirPattern::CharLiteral('x')
        );
    }

    #[test]
    fn unsupported_patterns_surface_clearly() {
        let mut ctx = SemaCtx::new();
        let or_pat = AstPattern::Or(vec![AstPattern::Wildcard]);
        match convert_pattern(&mut ctx, &or_pat, &HirType::I32, sp()) {
            HirPattern::Unsupported(msg) => assert!(msg.contains("or-pattern")),
            other => panic!("expected Unsupported, got {:?}", other),
        }
    }
}
