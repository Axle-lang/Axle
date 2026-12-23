//! `match value { arm1, arm2, ... }` — match expression.
//!
//! Each arm carries a `HirPattern` lowered by
//! [`pattern_lower::convert_pattern`] (variant → `EnumVariant`, or →
//! `Or`, range → `IntRange`, …); the discriminant / `variant_index` /
//! field index are stamped here and read as-is by codegen (CONV-001).
//! Each arm's guard and body are lowered into HIR. The result type is
//! taken from the first non-`Error` arm's body (so an upstream error in
//! the first arm doesn't poison the whole match) — unless some arm yields
//! nothing, in which case the whole match does.
//!
//! Pattern-lowering helpers live in [`pattern_lower`], the exhaustiveness
//! proof in [`exhaustive`]; the orchestrator, the diagnostic choice and the
//! arm-reachability check stay here.

mod exhaustive;
mod pattern_lower;
mod pattern_variant;

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::expression::Expression as AstExpression;
use axle_ast::statement::MatchArm;
use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirMatch, HirMatchArm};
use axle_hir::pattern::HirPattern;

use crate::assignability::{join_branch_types, AssignContext};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::binary;
use crate::hir_builder::expr::convert_expression;
use exhaustive::{
    is_match_exhaustive, missing_enum_variants, pattern_covers_null, pattern_is_catch_all,
};
use pattern_lower::convert_pattern;

pub(crate) fn check(
    ctx: &mut LowerCtx,
    value: &AstExpression,
    arms: &[MatchArm],
    span: Span,
) -> HirExpr {
    let scrutinee = convert_expression(ctx, value);
    let scrutinee_ty = scrutinee.ty.clone();
    let mut hir_arms: Vec<HirMatchArm> = arms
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
                    ctx.err(SemanticError::match_guard_not_bool(&found, g.span));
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
    adopt_literal_widths_across(&mut hir_arms);
    // The result type is the first arm that both **yields** and is not already
    // diagnosed: an arm that leaves contributes no type, and an `Error` first arm
    // must not poison the match with cascaded mismatches.
    let yields = |a: &HirMatchArm| !a.body.leaves_join();
    let first_ty = hir_arms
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
    // One arm that yields nothing makes the whole match yield nothing — the
    // statement-position shape, where an arm ending on an expression sits
    // beside an empty one. `Unit` is what the arms agree on, and it overrides
    // the rule above; the page carries the slot it would otherwise mismatch.
    let yields_nothing = hir_arms
        .iter()
        .filter(|a| yields(a))
        .any(|a| matches!(a.body.ty, HirType::Unit));
    let ty = if yields_nothing {
        HirType::Unit
    } else {
        numeric_arms_join(&hir_arms, first_ty)
    };
    // All yielding arms must share a compatible type — the match collapses to
    // one slot. An arm that leaves is exempt for the same reason it does not
    // decide the type; a match that yields nothing is exempt as a whole.
    if !yields_nothing {
        // The first yielding arm gave the match its type; it is not compared
        // with itself.
        let yielding_arms = hir_arms.iter().filter(|arm| yields(arm));
        for arm in yielding_arms.skip(1) {
            if !ctx.is_assignable_in(&arm.body.ty, &ty, AssignContext::MatchArm) {
                let first = ctx.pretty_type(&ty);
                let this = ctx.pretty_type(&arm.body.ty);
                ctx.err(SemanticError::match_arm_mismatch(&first, &this, arm.span));
            }
        }
    }
    // Every yielding arm is brought to the match's type in the tree, so the
    // arms reach the one slot at one width without the emitter converting any.
    if !yields_nothing {
        for arm in hir_arms.iter_mut().filter(|arm| !arm.body.leaves_join()) {
            arm.body.widen_into(ctx.node_ids(), &ty);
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

/// Let a bare constant arm take the width of a typed numeric arm, pair by pair,
/// as the two branches of a ternary do, so `match k { 0 => x, _ => 255 }` with
/// `x : u8` yields a `u8`. A literal beside a signed arm keeps its own type, and
/// an arm that leaves contributes no type to meet.
fn adopt_literal_widths_across(arms: &mut [HirMatchArm]) {
    let mut bodies: Vec<&mut HirExpr> = arms
        .iter_mut()
        .filter(|arm| !arm.body.leaves_join() && arm.body.ty.is_numeric())
        .map(|arm| &mut arm.body)
        .collect();
    let mut remaining = bodies.as_mut_slice();
    while let Some((first, rest)) = remaining.split_first_mut() {
        for other in rest.iter_mut() {
            binary::adopt_literal_widths(first, other);
        }
        remaining = rest;
    }
}

/// The type a match whose arms are all numbers yields: the one every arm reaches
/// without loss, so a later arm wider than the first widens the whole match
/// instead of being narrowed into it. An arm that is not a number, or a pair with
/// no lossless join, leaves `first` standing and the arm check reports it.
fn numeric_arms_join(arms: &[HirMatchArm], first: HirType) -> HirType {
    if !first.is_numeric() {
        return first;
    }
    let mut joined = first;
    for arm in arms.iter().filter(|arm| !arm.body.leaves_join()) {
        if !arm.body.ty.is_numeric() {
            continue;
        }
        if let Some(next) = join_branch_types(&joined, &arm.body.ty) {
            joined = next;
        }
    }
    joined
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
        || is_match_exhaustive(arms, scrutinee_ty, &ctx.program.globals)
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
            // A nullable non-enum (`i32 | null`, …) whose `null` case no unguarded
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
/// Two ways an arm dies. **After an unguarded catch-all arm**: codegen builds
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
///
/// "Irrefutable" here is the pattern's own shape (`pattern_is_catch_all`),
/// not the exhaustiveness proof: a struct pattern of bindings makes the
/// match exhaustive, and the `_` an author wrote after it stays accepted.
fn check_arm_reachability(ctx: &mut LowerCtx, arms: &[HirMatchArm]) {
    let mut hit_catch_all = false;
    let mut claimed: HashSet<LiteralKey> = HashSet::new();
    for arm in arms {
        if hit_catch_all {
            ctx.err(SemanticError::unreachable_match_arm(arm.span));
        } else if arm.guard.is_none() {
            if let Some(keys) = literal_keys(&arm.pattern) {
                if keys.iter().all(|k| claimed.contains(k)) {
                    ctx.err(SemanticError::duplicate_match_arm(arm.span));
                }
                claimed.extend(keys);
            }
        }
        if arm.guard.is_none() && pattern_is_catch_all(&arm.pattern) {
            hit_catch_all = true;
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
    Str(axle_hir_core::ids::StringId),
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

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
