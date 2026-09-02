//! `match value { arm1, arm2, ... }` — match expression.
//!
//! Each arm carries a `HirPattern` lowered by
//! [`pattern_lower::convert_pattern`] (variant → `EnumVariant`, or →
//! `Or`, range → `IntRange`, …); the discriminant / `variant_index` /
//! field index are stamped here and read as-is by codegen (CONV-001).
//! Each arm's guard and body are lowered into HIR. The result type is
//! taken from the first non-`Error` arm's body (so an upstream error in
//! the first arm doesn't poison the whole match).
//!
//! Pattern-lowering helpers live in [`pattern_lower`]; the
//! orchestrator + exhaustiveness check stay here.

mod pattern_lower;
mod pattern_variant;

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use axle_ast::statement::MatchArm;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirMatch, HirMatchArm, HirPattern, HirType, LocalId};
use std::collections::{HashMap, HashSet};

use pattern_lower::convert_pattern;
use pattern_variant::{enum_def, peel_user_id};

pub(crate) fn check(
    ctx: &mut LowerCtx,
    value: &AstExpression,
    arms: &[MatchArm],
    span: Span,
) -> HirExpr {
    let scrutinee = convert_expression(ctx, value);
    let scrutinee_ty = scrutinee.ty.clone();
    let hir_arms: Vec<HirMatchArm> = arms
        .iter()
        .map(|arm| {
            // Each arm owns its scope so a `Binding` pattern from one
            // arm doesn't leak into the next. Both guard and body are
            // lowered inside that scope so `Some(x) if x > 0`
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
    // Result type is the first arm that both **yields** and is not already
    // diagnosed.
    //
    // A diverging arm contributes no type — the usual `never` rule. `1 => {
    // return 11; }` hands nothing back, and its body reads `Unit` only because
    // a block that exits has no value to be typed by; measuring the match
    // against it types `match m { 1 => { return 11; } _ => 22 }` as `Unit`
    // while it plainly yields an `i32` on the second arm. What that costs is
    // not a wrong diagnostic: the tail-expression router then declines to
    // route the value, and the function runs off its own end.
    //
    // An `Error` arm is skipped for the neighbouring reason — an
    // already-diagnosed first arm must not poison the whole match and cascade
    // false mismatches onto every later one.
    //
    // The fallbacks, in order: every arm diverges, so the match really does
    // yield nothing and the first non-`Error` type (its `Unit`) is right; then
    // the first arm's type (all-`Error`); then `Unit` (no arms). A full LUB
    // across the yielding arms is open work.
    let yields = |a: &HirMatchArm| !axle_hir::control_flow::expr_diverges(&a.body);
    let ty = hir_arms
        .iter()
        .filter(|a| yields(a))
        .map(|a| &a.body.ty)
        .find(|t| !matches!(t, HirType::Error))
        .or_else(|| {
            hir_arms
                .iter()
                .map(|a| &a.body.ty)
                .find(|t| !matches!(t, HirType::Error))
        })
        .or_else(|| hir_arms.first().map(|a| &a.body.ty))
        .cloned()
        .unwrap_or(HirType::Unit);
    // All arm bodies that yield must share a compatible type — the whole match
    // expression collapses to one slot, so mixing `42` and `"text"` across arms
    // is a hard error. A diverging arm is exempt for the same reason it does not
    // decide the type: it reaches the slot on no path.
    for arm in hir_arms.iter().skip(1).filter(|a| yields(a)) {
        if !ctx.is_assignable_in(&arm.body.ty, &ty, AssignContext::MatchArm) {
            let first = ctx.pretty_type(&ty);
            let this = ctx.pretty_type(&arm.body.ty);
            ctx.err(SemanticError::match_arm_mismatch(&first, &this, arm.span));
        }
    }
    check_exhaustiveness(ctx, &hir_arms, &scrutinee_ty, span);
    check_arm_reachability(ctx, &hir_arms);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Match(HirMatch {
            scrutinee: Box::new(scrutinee),
            arms: hir_arms,
        }),
    )
}

/// Emit a non-exhaustive diagnostic unless the arms cover every value.
/// An uncovered match leaves the codegen `unreachable` block live at
/// runtime (trap / undef). Skipped when the scrutinee already carries an
/// upstream `HirType::Error`, so we don't pile on an existing error.
fn check_exhaustiveness(
    ctx: &mut LowerCtx,
    arms: &[HirMatchArm],
    scrutinee_ty: &HirType,
    span: Span,
) {
    if matches!(scrutinee_ty, HirType::Error)
        || is_match_exhaustive(arms, scrutinee_ty, &ctx.fn_ctx.const_bool_locals)
    {
        return;
    }
    match missing_enum_variants(ctx, arms, scrutinee_ty) {
        // Enum scrutinee with every variant covered — exhaustive, no `_`.
        Some(missing) if missing.is_empty() => {}
        // Enum scrutinee with gaps — name them.
        Some(missing) => {
            let pretty = ctx.pretty_type(scrutinee_ty);
            ctx.err(SemanticError::match_not_exhaustive_enum(
                &pretty,
                &missing.join(", "),
                span,
            ));
        }
        // Non-enum, non-bool, no irrefutable arm.
        None => {
            let pretty = ctx.pretty_type(scrutinee_ty);
            // A nullable non-enum (`i32?`, …) whose `null` case no unguarded
            // arm covers: name `null` explicitly, consistent with the
            // nullable-enum path, instead of the generic message.
            let null_uncovered = matches!(scrutinee_ty, HirType::Nullable(_))
                && !arms
                    .iter()
                    .any(|a| a.guard.is_none() && pattern_covers_null(&a.pattern));
            if null_uncovered {
                ctx.err(SemanticError::match_not_exhaustive_nullable(&pretty, span));
            } else {
                ctx.err(SemanticError::match_not_exhaustive(&pretty, span));
            }
        }
    }
}

/// Flag every arm the chain can never reach.
///
/// Two ways an arm dies. **After an irrefutable one**: codegen builds
/// the if/else chain in source order and the wildcard / bare binding
/// consumes every remaining value, so `match x { _ => 1, 2 => 3 }` is a
/// typo. **After the same literal**: `match x { 0 => a, 0 => b }` tests
/// `0` twice and the second test can never be the first to succeed.
///
/// The literal half exists because the failure is silent and the
/// spelling invites it — a `match` over a set of command strings is
/// exactly where a repeated arm gets written and exactly where nothing
/// downstream complains. An arm is flagged only when it is *entirely*
/// literal and **every** value it names is already claimed, so
/// `0 => …, 0 | 1 => …` leaves the second arm alone: it still answers
/// for `1`.
///
/// A guarded arm neither claims nor is flagged. Its guard may fail, so
/// a later arm testing the same literal is genuinely reachable.
fn check_arm_reachability(ctx: &mut LowerCtx, arms: &[HirMatchArm]) {
    let mut hit_irrefutable = false;
    let mut claimed: HashSet<LiteralKey> = HashSet::new();
    for arm in arms {
        if hit_irrefutable {
            ctx.err(SemanticError::unreachable_match_arm(arm.span));
        } else if arm.guard.is_none() {
            if let Some(keys) = literal_keys(&arm.pattern) {
                if keys.iter().all(|k| claimed.contains(k)) {
                    ctx.err(SemanticError::duplicate_match_arm(arm.span));
                }
                claimed.extend(keys);
            }
        }
        if arm.guard.is_none() && pattern_is_irrefutable(&arm.pattern) {
            hit_irrefutable = true;
        }
    }
}

/// One value a literal arm claims. Comparable where `HirPattern` is not:
/// the enum carries only the payload that decides equality, so two arms
/// naming the same value collide here even though the patterns around
/// them differ.
///
/// A string is keyed by its interned [`StringId`], not its text —
/// `intern_string` dedupes, so equal spellings already share an id and
/// distinct ids mean distinct content.
#[derive(PartialEq, Eq, Hash)]
enum LiteralKey {
    Int(i128),
    Bool(bool),
    Char(char),
    Str(axle_hir::StringId),
}

/// Every value `pat` claims, or `None` when the pattern is not made of
/// literals alone.
///
/// `None` is the conservative answer and it runs toward *silence*: a
/// pattern this cannot enumerate — a range, a struct, a const reference,
/// an enum variant — claims nothing and is never flagged. That leaves
/// real duplicates undetected in those shapes, which is the failure to
/// take; the opposite one rejects a program that compiles correctly.
fn literal_keys(pat: &HirPattern) -> Option<Vec<LiteralKey>> {
    match pat {
        HirPattern::IntLiteral(n) => Some(vec![LiteralKey::Int(*n)]),
        HirPattern::BoolLiteral(b) => Some(vec![LiteralKey::Bool(*b)]),
        HirPattern::CharLiteral(c) => Some(vec![LiteralKey::Char(*c)]),
        HirPattern::StringLiteral { value, .. } => Some(vec![LiteralKey::Str(*value)]),
        HirPattern::Or(branches) => branches
            .iter()
            .map(literal_keys)
            .collect::<Option<Vec<_>>>()
            .map(|nested| nested.into_iter().flatten().collect()),
        HirPattern::Wildcard
        | HirPattern::Binding(_)
        | HirPattern::NullLiteral
        | HirPattern::IntRange { .. }
        | HirPattern::ConstEq { .. }
        | HirPattern::Struct { .. }
        | HirPattern::EnumVariant { .. }
        | HirPattern::Unsupported(_) => None,
    }
}

/// `true` when a pattern matches every value: a root wildcard / binding
/// (via [`HirPattern::matches_any`]), or an or-pattern with at least one
/// irrefutable branch — so `1 | _` is recognised as total. Kept separate
/// from `matches_any` (a root-only primitive whose contract is correct)
/// so the descent into `Or` lives only in the exhaustiveness logic.
fn pattern_is_irrefutable(pat: &HirPattern) -> bool {
    pat.matches_any()
        || matches!(pat, HirPattern::Or(branches) if branches.iter().any(pattern_is_irrefutable))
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
fn is_match_exhaustive(
    arms: &[HirMatchArm],
    scrutinee_ty: &HirType,
    const_bools: &HashMap<LocalId, bool>,
) -> bool {
    let irrefutable =
        |arm: &HirMatchArm| arm.guard.is_none() && pattern_is_irrefutable(&arm.pattern);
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
            collect_bool_literals(&arm.pattern, const_bools, &mut has_true, &mut has_false);
        }
        return has_true && has_false;
    }
    false
}

/// For an enum scrutinee, the variant names not covered by any unguarded
/// arm (empty ⇒ exhaustive). `None` when the scrutinee isn't an enum — the
/// caller falls back to the generic non-exhaustive diagnostic. A guarded
/// arm never contributes coverage (its guard may reject the value).
fn missing_enum_variants(
    ctx: &LowerCtx,
    arms: &[HirMatchArm],
    scrutinee_ty: &HirType,
) -> Option<Vec<String>> {
    let enum_id = peel_user_id(scrutinee_ty)?;
    let (_, variants) = enum_def(ctx, enum_id)?;
    let variant_names: Vec<String> = variants.iter().map(|v| v.name.clone()).collect();
    let mut covered = HashSet::new();
    let mut null_covered = false;
    for arm in arms {
        if arm.guard.is_none() {
            collect_covered_variants(&arm.pattern, &mut covered);
            null_covered = null_covered || pattern_covers_null(&arm.pattern);
        }
    }
    let mut missing: Vec<String> = variant_names
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !covered.contains(&(*i as u32)))
        .map(|(_, name)| name)
        .collect();
    // A `Nullable<Enum>` scrutinee (`Color?`) carries `null` as an extra
    // inhabitant no enum variant covers. Without an arm matching it the
    // match falls through to codegen's `unreachable` block on a null
    // scrutinee — a runtime trap. Count `null` as an obligation so an
    // all-variants-but-no-null match is reported non-exhaustive.
    if matches!(scrutinee_ty, HirType::Nullable(_)) && !null_covered {
        missing.push("null".to_string());
    }
    Some(missing)
}

/// Collect the variant indices an enum pattern covers, descending into
/// or-pattern branches. Used by [`missing_enum_variants`].
fn collect_covered_variants(pat: &HirPattern, covered: &mut HashSet<u32>) {
    match pat {
        HirPattern::EnumVariant { variant_index, .. } => {
            covered.insert(*variant_index);
        }
        HirPattern::Or(branches) => {
            for b in branches {
                collect_covered_variants(b, covered);
            }
        }
        // Enumerated, not wildcarded: a later pattern variant that can cover
        // an enum variant must break this walk rather than be skipped in
        // silence, which reads as a non-exhaustive match on a match that is.
        HirPattern::Wildcard
        | HirPattern::Binding(_)
        | HirPattern::IntLiteral(_)
        | HirPattern::BoolLiteral(_)
        | HirPattern::CharLiteral(_)
        | HirPattern::StringLiteral { .. }
        | HirPattern::NullLiteral
        | HirPattern::IntRange { .. }
        | HirPattern::ConstEq { .. }
        | HirPattern::Struct { .. }
        | HirPattern::Unsupported(_) => {}
    }
}

/// `true` when a pattern matches a `null` scrutinee — an explicit `null`
/// literal (also inside an or-pattern) or an irrefutable wildcard /
/// binding. Used by [`missing_enum_variants`] to decide whether a
/// `Nullable<Enum>` match covers its `null` inhabitant.
fn pattern_covers_null(pat: &HirPattern) -> bool {
    match pat {
        HirPattern::NullLiteral => true,
        HirPattern::Or(branches) => branches.iter().any(pattern_covers_null),
        other => other.matches_any(),
    }
}

/// Walk a pattern looking for `bool`-covering leaves (including those
/// inside an or-pattern). A `BoolLiteral` covers its value directly; a
/// `ConstEq` whose value is a `const` boolean local (`match b { YES => …
/// }`) covers the recorded value of that const. Used by
/// [`is_match_exhaustive`].
fn collect_bool_literals(
    pat: &HirPattern,
    const_bools: &HashMap<LocalId, bool>,
    has_true: &mut bool,
    has_false: &mut bool,
) {
    match pat {
        HirPattern::BoolLiteral(true) => *has_true = true,
        HirPattern::BoolLiteral(false) => *has_false = true,
        HirPattern::ConstEq { value, .. } => {
            if let HirExprKind::Local(id) = &value.kind {
                match const_bools.get(id) {
                    Some(true) => *has_true = true,
                    Some(false) => *has_false = true,
                    None => {}
                }
            }
        }
        HirPattern::Or(branches) => {
            for b in branches {
                collect_bool_literals(b, const_bools, has_true, has_false);
            }
        }
        // Enumerated for the same reason as `collect_covered_variants`: a
        // later variant that can pin a `bool` must break this walk.
        HirPattern::Wildcard
        | HirPattern::Binding(_)
        | HirPattern::IntLiteral(_)
        | HirPattern::CharLiteral(_)
        | HirPattern::StringLiteral { .. }
        | HirPattern::NullLiteral
        | HirPattern::IntRange { .. }
        | HirPattern::Struct { .. }
        | HirPattern::EnumVariant { .. }
        | HirPattern::Unsupported(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::pattern::Pattern as AstPattern;
    use axle_ast::{Expression, ExpressionKind, NodeId};
    use axle_hir::HirTypeDef;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> Expression {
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

    /// `{ return 42; }` — an arm that exits. Its body reads `Unit` because a
    /// block that exits has no value to be typed by.
    fn returning_arm(on: i128) -> MatchArm {
        use axle_ast::statement::{Block, Statement, StatementKind};
        MatchArm {
            pattern: AstPattern::Literal(int(on)),
            guard: None,
            body: Expression::new(
                ExpressionKind::Block(Block {
                    statements: vec![Statement::new(
                        StatementKind::Return(Some(int(42))),
                        sp(),
                        NodeId::new(0),
                    )],
                    span: sp(),
                }),
                sp(),
                NodeId::new(0),
            ),
            span: sp(),
        }
    }

    /// The catch-all, written last so no arm sits behind an irrefutable one.
    fn yielding_arm(v: i128) -> MatchArm {
        MatchArm {
            pattern: AstPattern::Wildcard,
            guard: None,
            body: int(v),
            span: sp(),
        }
    }

    /// A diverging arm contributes no type — the usual `never` rule. Written
    /// **first**, so a rule that reads the first arm picks its `Unit` and the
    /// match stops yielding: the tail-expression router then declines to route
    /// the value and the function runs off its own end, which is undefined
    /// behaviour and not local to it.
    #[test]
    fn test_match_type_comes_from_the_arm_that_yields_not_the_one_that_exits() {
        let mut ctx = LowerCtx::new();
        let e = check(
            &mut ctx,
            &int(1),
            &[returning_arm(0), yielding_arm(22)],
            sp(),
        );
        assert_eq!(
            e.ty,
            HirType::I32,
            "the yielding arm decides, whichever position it is written in"
        );
    }

    /// The other half: every arm exits, so the match really does yield
    /// nothing and `Unit` is the answer. Without it the rule above would be
    /// "skip diverging arms" with no floor, and a match of only such arms
    /// would fall through to a type nobody stated.
    #[test]
    fn test_match_of_only_exiting_arms_is_unit() {
        let mut ctx = LowerCtx::new();
        let e = check(
            &mut ctx,
            &int(1),
            &[returning_arm(0), returning_arm(1)],
            sp(),
        );
        assert_eq!(e.ty, HirType::Unit);
    }

    /// A diverging arm is exempt from the arm-compatibility check for the same
    /// reason it does not decide the type: it reaches the slot on no path.
    /// Measured against the yielding arm's `i32`, its `Unit` would be a
    /// mismatch reported on correct code — so the check is run over three arms
    /// with the exiting one in the middle, where a positional rule would miss
    /// it.
    #[test]
    fn test_an_exiting_arm_is_not_measured_against_the_yielding_one() {
        let mut ctx = LowerCtx::new();
        let e = check(
            &mut ctx,
            &int(1),
            &[returning_arm(0), yielding_arm(22)],
            sp(),
        );
        assert_eq!(e.ty, HirType::I32);
        assert!(
            !ctx.errors.iter().any(|e| e.message.contains("match arm")),
            "an arm that exits is compatible with anything: {:?}",
            ctx.errors
        );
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
        // Variant patterns are not lowered yet. Pin the contract:
        // every unimplemented pattern shape must land as
        // `HirPattern::Unsupported(_)` rather than panic, so the
        // diagnostic surfaces cleanly through the match check.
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
    fn or_pattern_with_wildcard_branch_is_irrefutable() {
        // `1 | _` must be recognised as total: the descent into the
        // `Or` finds the wildcard branch, so the helper returns true
        // even though `matches_any` (root-only) does not.
        let total = HirPattern::Or(vec![HirPattern::IntLiteral(1), HirPattern::Wildcard]);
        assert!(pattern_is_irrefutable(&total));
        // A guarded total arm still covers everything, so `match x { 1 | _ => … }`
        // is exhaustive (no `match_not_exhaustive` over-report).
        let arm = HirMatchArm {
            pattern: total,
            guard: None,
            body: HirExpr::new(
                axle_hir::HirNodeId::new(0),
                sp(),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            ),
            span: sp(),
        };
        assert!(is_match_exhaustive(&[arm], &HirType::I32, &HashMap::new()));
        // A plain literal-only or-pattern stays refutable.
        let refutable = HirPattern::Or(vec![HirPattern::IntLiteral(1), HirPattern::IntLiteral(2)]);
        assert!(!pattern_is_irrefutable(&refutable));
    }

    /// `match x { _ => …, 2 => … }` — the literal arm sits behind an
    /// unguarded wildcard, so `check_arm_reachability` flags it as dead
    /// code via `unreachable_match_arm`.
    #[test]
    fn test_match_unreachable_arm_after_wildcard_errors() {
        let mut ctx = LowerCtx::new();
        let arms = [
            MatchArm {
                pattern: AstPattern::Wildcard,
                guard: None,
                body: int(1),
                span: sp(),
            },
            MatchArm {
                pattern: AstPattern::Literal(int(2)),
                guard: None,
                body: int(3),
                span: sp(),
            },
        ];
        let _ = check(&mut ctx, &int(0), &arms, sp());
        let errs = ctx.take_errors();
        assert_eq!(
            errs.len(),
            1,
            "exactly the reachability diagnostic, got {errs:?}"
        );
        assert!(errs[0].message.contains("unreachable"));
    }

    /// Arms yielding `i32` then `bool` cannot collapse into the match's
    /// single value slot — the second arm is diagnosed against the first
    /// arm's type, and the match keeps that first type (no cascade).
    #[test]
    fn test_match_arm_type_mismatch_errors() {
        let mut ctx = LowerCtx::new();
        let bool_lit = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let arms = [
            MatchArm {
                pattern: AstPattern::Literal(int(1)),
                guard: None,
                body: int(10),
                span: sp(),
            },
            MatchArm {
                pattern: AstPattern::Wildcard,
                guard: None,
                body: bool_lit,
                span: sp(),
            },
        ];
        let e = check(&mut ctx, &int(0), &arms, sp());
        assert_eq!(e.ty, HirType::I32, "the match keeps the first arm's type");
        let errs = ctx.take_errors();
        assert_eq!(
            errs.len(),
            1,
            "exactly the arm-type diagnostic, got {errs:?}"
        );
        assert!(errs[0].message.contains("Match arms must share a type"));
    }

    /// A one-arm match on a three-variant enum is non-exhaustive; the
    /// diagnostic must NAME each uncovered variant (`match_not_exhaustive_enum`),
    /// not fall back to the generic "not exhaustive" wording.
    #[test]
    fn test_match_enum_missing_variant_named() {
        use crate::hir_builder::scope::{Symbol, SymbolKind};
        use axle_ast::Mutability;
        use axle_hir::HirEnumVariant;
        let mut ctx = LowerCtx::new();
        let variant = |name: &str, d: i64| HirEnumVariant {
            name: name.into(),
            fields: vec![],
            discriminant: d,
            span: sp(),
        };
        let enum_id = ctx.program.push_type(HirTypeDef::Enum {
            name: "Color".into(),
            backing: HirType::I32,
            implements: Vec::new(),
            methods: Vec::new(),
            variants: vec![variant("Red", 0), variant("Green", 1), variant("Blue", 2)],
            span: sp(),
        });
        // Enum-typed scrutinee: a local `c : Color` referenced by name.
        let local = ctx.alloc_local_id();
        ctx.fn_ctx.scope.declare(
            "c".into(),
            Symbol {
                kind: SymbolKind::Local(local),
                ty: HirType::User(enum_id),
                mutability: Mutability::Mutable,
            },
        );
        let scrut = Expression::new(ExpressionKind::Identifier("c".into()), sp(), NodeId::new(0));
        let arm = MatchArm {
            pattern: AstPattern::Variant {
                name: "Red".into(),
                bindings: vec![],
            },
            guard: None,
            body: int(1),
            span: sp(),
        };
        let _ = check(&mut ctx, &scrut, &[arm], sp());
        let errs = ctx.take_errors();
        assert_eq!(
            errs.len(),
            1,
            "exactly the exhaustiveness diagnostic, got {errs:?}"
        );
        assert!(
            errs[0].message.contains("Green") && errs[0].message.contains("Blue"),
            "missing variants must be named, got: {}",
            errs[0].message
        );
        assert!(
            !errs[0].message.contains("Red"),
            "a covered variant must not be listed as missing, got: {}",
            errs[0].message
        );
    }

    /// Seed a three-variant `Color` enum and a scrutinee expression
    /// typed `Color | null`, returning the arm-building context. The
    /// scrutinee is a local `c : Color?` referenced by name.
    fn nullable_enum_scrutinee(ctx: &mut LowerCtx) -> Expression {
        use crate::hir_builder::scope::{Symbol, SymbolKind};
        use axle_ast::Mutability;
        use axle_hir::HirEnumVariant;
        let variant = |name: &str, d: i64| HirEnumVariant {
            name: name.into(),
            fields: vec![],
            discriminant: d,
            span: sp(),
        };
        let enum_id = ctx.program.push_type(HirTypeDef::Enum {
            name: "Color".into(),
            backing: HirType::I32,
            implements: Vec::new(),
            methods: Vec::new(),
            variants: vec![variant("Red", 0), variant("Green", 1), variant("Blue", 2)],
            span: sp(),
        });
        let local = ctx.alloc_local_id();
        ctx.fn_ctx.scope.declare(
            "c".into(),
            Symbol {
                kind: SymbolKind::Local(local),
                ty: HirType::Nullable(Box::new(HirType::User(enum_id))),
                mutability: Mutability::Mutable,
            },
        );
        Expression::new(ExpressionKind::Identifier("c".into()), sp(), NodeId::new(0))
    }

    fn variant_arm(name: &str) -> MatchArm {
        MatchArm {
            pattern: AstPattern::Variant {
                name: name.into(),
                bindings: vec![],
            },
            guard: None,
            body: int(1),
            span: sp(),
        }
    }

    /// A `match` over a `Color | null` scrutinee that covers every enum
    /// variant but omits the `null` case is non-exhaustive: `null` is an
    /// extra inhabitant, so the diagnostic must list it as missing rather
    /// than accept the match (which would trap in codegen on a null value).
    #[test]
    fn test_match_nullable_enum_missing_null_arm_errors() {
        let mut ctx = LowerCtx::new();
        let scrut = nullable_enum_scrutinee(&mut ctx);
        let arms = [
            variant_arm("Red"),
            variant_arm("Green"),
            variant_arm("Blue"),
        ];
        let _ = check(&mut ctx, &scrut, &arms, sp());
        let errs = ctx.take_errors();
        assert_eq!(
            errs.len(),
            1,
            "exactly the exhaustiveness diagnostic, got {errs:?}"
        );
        assert!(
            errs[0].message.contains("null"),
            "the missing `null` case must be named, got: {}",
            errs[0].message
        );
    }

    /// The same match with an explicit `null => …` arm is exhaustive:
    /// every enum variant plus the `null` inhabitant is covered, so sema
    /// raises no non-exhaustiveness diagnostic.
    #[test]
    fn test_match_nullable_enum_with_null_arm_is_exhaustive() {
        let mut ctx = LowerCtx::new();
        let scrut = nullable_enum_scrutinee(&mut ctx);
        let null_arm = MatchArm {
            pattern: AstPattern::Literal(Expression::new(
                ExpressionKind::NullLiteral,
                sp(),
                NodeId::new(0),
            )),
            guard: None,
            body: int(0),
            span: sp(),
        };
        let arms = [
            variant_arm("Red"),
            variant_arm("Green"),
            variant_arm("Blue"),
            null_arm,
        ];
        let _ = check(&mut ctx, &scrut, &arms, sp());
        let errs = ctx.take_errors();
        assert!(
            errs.is_empty(),
            "an all-variants + null match is exhaustive, got {errs:?}"
        );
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
