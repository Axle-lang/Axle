//! `match value { arm1, arm2, ... }` — match expression.
//!
//! The HIR's `HirMatchArm` still carries the AST `Pattern` verbatim
//! (see the `NOTE` on `HirMatchArm` in `axle_hir::expr`): there is
//! no `HirPattern` yet, so pattern matching semantics remain an
//! AST-level concern for now. We walk each arm's guard and body,
//! but leave the pattern untouched. The result type is taken from
//! the first arm's body (MVP).

use super::super::super::ctx::LowerCtx;
use super::super::super::scope::{Symbol, SymbolKind};
use super::super::convert_expression;
use crate::assignability::AssignContext;
use crate::error::msg::pattern as pat_msg;
use crate::error::SemanticError;
use axle_ast::expression::ExpressionKind as AstKind;
use axle_ast::pattern::Pattern as AstPattern;
use axle_ast::statement::MatchArm;
use axle_ast::Expression as AstExpression;
use axle_ast::Mutability;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirLocal, HirMatch, HirMatchArm, HirPattern, HirType};

/// Convert an AST pattern to a HIR pattern. Shapes that codegen
/// does not yet lower surface as [`HirPattern::Unsupported`] so the
/// codegen side can emit `CodegenError::Unsupported` instead of
/// silently matching `false`.
///
/// `Binding(name)` allocates a fresh `LocalId` bound to the
/// scrutinee type and pushes it into the current scope +
/// `current_locals` so the arm body resolves references to it.
/// Callers should `scope.push()` before and `scope.pop()` after
/// converting an arm so bindings stay local to the arm body.
fn convert_pattern(
    ctx: &mut LowerCtx,
    p: &AstPattern,
    scrutinee_ty: &HirType,
    span: Span,
) -> HirPattern {
    match p {
        AstPattern::Wildcard => HirPattern::Wildcard,
        AstPattern::Binding(name) => {
            let local = ctx.alloc_local_id();
            ctx.fn_ctx.scope.declare(
                name.clone(),
                Symbol {
                    kind: SymbolKind::Local(local),
                    ty: scrutinee_ty.clone(),
                    mutability: Mutability::Mutable,
                },
            );
            ctx.fn_ctx.current_locals.push(HirLocal {
                id: local,
                name: name.clone(),
                ty: scrutinee_ty.clone(),
                span,
                slot_class: axle_hir::SlotClass::default(),
            });
            HirPattern::Binding(local)
        }
        AstPattern::Literal(expr) => match &expr.kind {
            AstKind::IntLiteral(n) => HirPattern::IntLiteral(*n),
            AstKind::BoolLiteral(b) => HirPattern::BoolLiteral(*b),
            AstKind::CharLiteral(c) => HirPattern::CharLiteral(*c),
            AstKind::NullLiteral => {
                // `null` only makes sense against a `Nullable<T>`
                // scrutinee — a non-null binding can never equal
                // null, so an arm that pattern-matches `null` is
                // dead code. Reject statically (E0001) instead of
                // letting codegen emit an `is_null` check that
                // can't fire.
                if !matches!(scrutinee_ty, HirType::Nullable(_) | HirType::Error) {
                    let pretty = ctx.pretty_type(scrutinee_ty);
                    ctx.err(SemanticError::null_pattern_on_non_nullable(&pretty, span));
                    HirPattern::Unsupported(pat_msg::NULL_ON_NON_NULLABLE)
                } else {
                    HirPattern::NullLiteral
                }
            }
            AstKind::FloatLiteral(_) => HirPattern::Unsupported(pat_msg::FLOAT_LITERAL),
            AstKind::StringLiteral(_) => HirPattern::Unsupported(pat_msg::STRING_LITERAL),
            _ => HirPattern::Unsupported(pat_msg::NON_LITERAL_EXPR),
        },
        AstPattern::Variant { .. } => HirPattern::Unsupported(pat_msg::VARIANT),
        AstPattern::Or(alternatives) => convert_or_pattern(ctx, alternatives, scrutinee_ty, span),
        AstPattern::Range {
            start,
            end,
            inclusive,
        } => convert_range_pattern(ctx, start, end, *inclusive),
        AstPattern::Struct { name, fields } => {
            convert_struct_pattern(ctx, name, fields, scrutinee_ty, span)
        }
    }
}

/// Lower a struct-destructuring pattern (`Point { x: 0 }`) to its
/// HIR form. Resolves the type name through the IdTable, checks
/// that the scrutinee's underlying class type matches, and lowers
/// each listed field's sub-pattern.
fn convert_struct_pattern(
    ctx: &mut LowerCtx,
    name: &str,
    fields: &[(String, AstPattern)],
    scrutinee_ty: &HirType,
    span: Span,
) -> HirPattern {
    // Resolve the named type. Unknown names surface a typed
    // diagnostic — same path as `field_access`'s field-not-found.
    let Some(class_id) = ctx.naming.ids.lookup_type(name) else {
        ctx.err(SemanticError::struct_pattern_unknown_type(name, span));
        return HirPattern::Unsupported(pat_msg::STRUCT_UNKNOWN_TYPE);
    };
    // Scrutinee must peel down to the same class id; otherwise the
    // pattern can never match. Without RTTI we can't check at
    // runtime, so a static mismatch is a hard error.
    let scrutinee_class = super::super::access::receiver_type_id(scrutinee_ty);
    if scrutinee_class != Some(class_id) {
        let actual = ctx.pretty_type(scrutinee_ty);
        ctx.err(SemanticError::struct_pattern_type_mismatch(
            name, &actual, span,
        ));
        return HirPattern::Unsupported(pat_msg::STRUCT_TYPE_MISMATCH);
    }
    let mut hir_fields = Vec::with_capacity(fields.len());
    for (field_name, sub) in fields {
        let Some((idx, field_ty)) = super::super::access::lookup_field(ctx, class_id, field_name)
        else {
            ctx.err(SemanticError::field_not_found(
                &ctx.pretty_type_id(class_id),
                field_name,
                span,
            ));
            return HirPattern::Unsupported(pat_msg::STRUCT_UNKNOWN_FIELD);
        };
        let sub_hir = convert_pattern(ctx, sub, &field_ty, span);
        hir_fields.push((idx, sub_hir));
    }
    HirPattern::Struct {
        class_id,
        fields: hir_fields,
    }
}

/// Lower an or-pattern (`a | b | c`) to its HIR form. Each branch
/// is lowered independently; a branch that introduces a `Binding`
/// is rejected (would need every branch to bind the same names,
/// not in scope for the MVP).
fn convert_or_pattern(
    ctx: &mut LowerCtx,
    alternatives: &[AstPattern],
    scrutinee_ty: &HirType,
    span: Span,
) -> HirPattern {
    let mut hir_branches = Vec::with_capacity(alternatives.len());
    for alt in alternatives {
        let sub = convert_pattern(ctx, alt, scrutinee_ty, span);
        if matches!(sub, HirPattern::Binding(_)) {
            return HirPattern::Unsupported(pat_msg::OR_BINDING);
        }
        hir_branches.push(sub);
    }
    HirPattern::Or(hir_branches)
}

/// Lower an AST range pattern (`lo..hi` / `lo..=hi`) to its HIR form.
/// Both bounds are arbitrary HIR expressions — codegen evaluates
/// them at the match site, so const-foldable bounds compile to the
/// same IR as before but named constants / locals also work. Sema
/// emits `Unsupported` only when a bound has type `Error`
/// (already-emitted upstream diagnostic) or non-numeric type.
fn convert_range_pattern(
    ctx: &mut LowerCtx,
    start: &AstExpression,
    end: &AstExpression,
    inclusive: bool,
) -> HirPattern {
    let lo = convert_expression(ctx, start);
    let hi = convert_expression(ctx, end);
    if !lo.ty.is_numeric() && !matches!(lo.ty, HirType::Error) {
        return HirPattern::Unsupported(pat_msg::RANGE_LO_NOT_NUMERIC);
    }
    if !hi.ty.is_numeric() && !matches!(hi.ty, HirType::Error) {
        return HirPattern::Unsupported(pat_msg::RANGE_HI_NOT_NUMERIC);
    }
    HirPattern::IntRange {
        lo: Box::new(lo),
        hi: Box::new(hi),
        inclusive,
    }
}

pub fn check(ctx: &mut LowerCtx, value: &AstExpression, arms: &[MatchArm], span: Span) -> HirExpr {
    let scrutinee = convert_expression(ctx, value);
    let scrutinee_ty = scrutinee.ty.clone();
    let hir_arms: Vec<HirMatchArm> = arms
        .iter()
        .map(|arm| {
            // Each arm owns its scope so a `Binding` pattern from one
            // arm doesn't leak into the next. Both guard and body are
            // lowered inside that scope so `pat @ Binding(x) if x > 0`
            // sees the bound `x`.
            let (pattern, guard, body) = ctx.with_scope(|ctx| {
                let pattern = convert_pattern(ctx, &arm.pattern, &scrutinee_ty, arm.span);
                let guard = arm.guard.as_ref().map(|g| convert_expression(ctx, g));
                let body = convert_expression(ctx, &arm.body);
                (pattern, guard, body)
            });
            // Guard must be Bool — surface a typed diagnostic instead
            // of letting codegen choke on a non-i1 value. `Error` ty
            // (already-emitted upstream diagnostic) flows through silently.
            if let Some(g) = &guard {
                if !matches!(g.ty, HirType::Bool | HirType::Error) {
                    let found = ctx.pretty_type(&g.ty);
                    ctx.err(crate::error::SemanticError::match_guard_not_bool(
                        &found, g.span,
                    ));
                }
            }
            HirMatchArm {
                pattern,
                guard,
                body,
                span: arm.span,
            }
        })
        .collect();
    let ty = hir_arms
        .first()
        .map(|a| a.body.ty.clone())
        .unwrap_or(HirType::Unit);
    // All arm bodies must share a compatible type — the whole
    // match expression collapses to one slot, so mixing `42` and
    // `"text"` across arms is a hard error.
    for arm in hir_arms.iter().skip(1) {
        if !ctx.is_assignable_in(&arm.body.ty, &ty, AssignContext::MatchArm) {
            let first = ctx.pretty_type(&ty);
            let this = ctx.pretty_type(&arm.body.ty);
            ctx.err(SemanticError::match_arm_mismatch(&first, &this, arm.span));
        }
    }
    // Exhaustiveness — every match must end on either an
    // irrefutable arm (`_` / unguarded `Binding`) or, for `bool`,
    // both literals covered. Without one of those the codegen
    // `unreachable` block is reachable at runtime, which traps
    // / yields undef. Skip when the scrutinee already carries an
    // upstream `HirType::Error` so we don't pile diagnostics on
    // top of an existing error.
    if !matches!(scrutinee_ty, HirType::Error) && !is_match_exhaustive(&hir_arms, &scrutinee_ty) {
        let pretty = ctx.pretty_type(&scrutinee_ty);
        ctx.err(SemanticError::match_not_exhaustive(&pretty, span));
    }
    // Once an irrefutable unguarded arm has fired, every subsequent
    // arm is dead code: the codegen builds the if/else chain in
    // source order and the wildcard / bare binding consumes every
    // remaining value. Surface a typed diagnostic so a typo like
    // `match x { _ => 1, 2 => 3 }` doesn't compile silently.
    let mut hit_irrefutable = false;
    for arm in &hir_arms {
        if hit_irrefutable {
            ctx.err(SemanticError::unreachable_match_arm(arm.span));
        }
        if arm.guard.is_none() && arm.pattern.matches_any() {
            hit_irrefutable = true;
        }
    }
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Match(HirMatch {
            scrutinee: Box::new(scrutinee),
            arms: hir_arms,
        }),
    )
}

/// `true` when sema can prove the arm list covers every value of
/// `scrutinee_ty`. Two cases pass:
///
/// 1. At least one arm is irrefutable — its pattern matches any
///    value AND there's no guard suppressing it. Wildcard and a
///    bare `Binding` qualify.
/// 2. The scrutinee is `bool` and both literals (`true` / `false`)
///    appear unguarded across the arm set. Or-pattern branches are
///    flattened.
///
/// Anything else returns `false` and the caller emits a
/// `match_not_exhaustive` diagnostic. We deliberately don't try to
/// prove integer / class exhaustiveness — those would need
/// range-coverage / closed-set analysis well beyond the MVP.
fn is_match_exhaustive(arms: &[HirMatchArm], scrutinee_ty: &HirType) -> bool {
    let irrefutable = |arm: &HirMatchArm| arm.guard.is_none() && arm.pattern.matches_any();
    if arms.iter().any(irrefutable) {
        return true;
    }
    if matches!(scrutinee_ty, HirType::Bool) {
        let mut has_true = false;
        let mut has_false = false;
        for arm in arms {
            if arm.guard.is_some() {
                continue;
            }
            collect_bool_literals(&arm.pattern, &mut has_true, &mut has_false);
        }
        return has_true && has_false;
    }
    false
}

/// Walk a pattern looking for `BoolLiteral` leaves (including those
/// inside an or-pattern). Used by [`is_match_exhaustive`].
fn collect_bool_literals(pat: &HirPattern, has_true: &mut bool, has_false: &mut bool) {
    match pat {
        HirPattern::BoolLiteral(true) => *has_true = true,
        HirPattern::BoolLiteral(false) => *has_false = true,
        HirPattern::Or(branches) => {
            for b in branches {
                collect_bool_literals(b, has_true, has_false);
            }
        }
        _ => {}
    }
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
        let mut ctx = LowerCtx::new();
        let scrut = int(1);
        let arm = MatchArm {
            pattern: AstPattern::Wildcard,
            guard: None,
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
        let mut ctx = LowerCtx::new();
        let e = check(&mut ctx, &int(1), &[], sp());
        assert_eq!(e.ty, HirType::Unit);
    }

    #[test]
    fn converts_wildcard_and_binding() {
        let mut ctx = LowerCtx::new();
        let p = convert_pattern(&mut ctx, &AstPattern::Wildcard, &HirType::I32, sp());
        assert!(matches!(p, HirPattern::Wildcard));
        // Binding allocates a LocalId and registers a HirLocal.
        let before = ctx.fn_ctx.current_locals.len();
        let pat = convert_pattern(
            &mut ctx,
            &AstPattern::Binding("x".into()),
            &HirType::I32,
            sp(),
        );
        assert!(matches!(pat, HirPattern::Binding(_)));
        assert_eq!(ctx.fn_ctx.current_locals.len(), before + 1);
    }

    #[test]
    fn converts_int_bool_char_literal_patterns() {
        let mut ctx = LowerCtx::new();
        let sp0 = Span::new(0, 1);
        let e = |k| Expression::new(k, sp0, NodeId::new(0));
        let p = convert_pattern(
            &mut ctx,
            &AstPattern::Literal(e(ExpressionKind::IntLiteral(42))),
            &HirType::I32,
            sp0,
        );
        assert!(matches!(p, HirPattern::IntLiteral(42)));
        let p = convert_pattern(
            &mut ctx,
            &AstPattern::Literal(e(ExpressionKind::BoolLiteral(true))),
            &HirType::Bool,
            sp0,
        );
        assert!(matches!(p, HirPattern::BoolLiteral(true)));
        let p = convert_pattern(
            &mut ctx,
            &AstPattern::Literal(e(ExpressionKind::CharLiteral('x'))),
            &HirType::Char,
            sp0,
        );
        assert!(matches!(p, HirPattern::CharLiteral('x')));
    }

    #[test]
    fn unsupported_patterns_surface_clearly() {
        let mut ctx = LowerCtx::new();
        // Variant patterns still aren't supported — the original
        // shape used to assert here. Keeps the structural invariant
        // (every unimplemented shape lands as `Unsupported`) live.
        let variant = AstPattern::Variant {
            name: "Some".into(),
            bindings: vec!["v".into()],
        };
        match convert_pattern(&mut ctx, &variant, &HirType::I32, sp()) {
            HirPattern::Unsupported(msg) => assert!(msg.contains("variant")),
            other => panic!("expected Unsupported, got {:?}", other),
        }
    }

    #[test]
    fn or_pattern_lowers_to_or_branches() {
        let mut ctx = LowerCtx::new();
        let pat = AstPattern::Or(vec![
            AstPattern::Literal(int(1)),
            AstPattern::Literal(int(2)),
        ]);
        match convert_pattern(&mut ctx, &pat, &HirType::I32, sp()) {
            HirPattern::Or(branches) => {
                assert_eq!(branches.len(), 2);
                assert!(matches!(branches[0], HirPattern::IntLiteral(1)));
                assert!(matches!(branches[1], HirPattern::IntLiteral(2)));
            }
            other => panic!("expected Or, got {:?}", other),
        }
    }

    #[test]
    fn or_pattern_with_binding_is_unsupported() {
        let mut ctx = LowerCtx::new();
        let pat = AstPattern::Or(vec![
            AstPattern::Literal(int(0)),
            AstPattern::Binding("x".into()),
        ]);
        match convert_pattern(&mut ctx, &pat, &HirType::I32, sp()) {
            HirPattern::Unsupported(msg) => assert!(msg.contains("binding inside or-pattern")),
            other => panic!("expected Unsupported, got {:?}", other),
        }
    }
}
