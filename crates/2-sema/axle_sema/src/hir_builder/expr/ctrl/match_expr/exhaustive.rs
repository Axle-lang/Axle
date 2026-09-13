//! Exhaustiveness of a `match` — the proof that the arm list covers every
//! value of the scrutinee, and the enumeration of what it misses.
//!
//! Entry: the arms are lowered and their patterns stamped. Exit: a verdict
//! (`is_match_exhaustive`), the uncovered enum variants
//! (`missing_enum_variants`), and the two pattern predicates the
//! reachability check shares (`pattern_is_irrefutable`, `pattern_covers_null`).
//! The walks enumerate every `HirPattern` variant rather than wildcarding,
//! so a pattern shape added later must declare what it covers.

use std::collections::{HashMap, HashSet};

use axle_hir::{HirConstValue, HirExprKind, HirGlobal, HirMatchArm, HirPattern, HirType, LocalId};

use super::pattern_variant::{enum_def, peel_user_id};
use crate::hir_builder::ctx::LowerCtx;

/// `true` when a pattern is a catch-all by its own shape — a root wildcard /
/// binding, or an or-pattern with such a branch — so a later arm can never
/// be the first to match. This is the reachability notion, narrower on
/// purpose than [`pattern_is_irrefutable`]: a struct pattern of bindings is
/// total against its scrutinee, but a `_` written after it is the arm the
/// language required before that totality was proven, and a program that
/// carries one is not rejected for having complied.
pub(super) fn pattern_is_catch_all(pat: &HirPattern) -> bool {
    match pat {
        HirPattern::Wildcard | HirPattern::Binding(_) => true,
        HirPattern::Or(branches) => branches.iter().any(pattern_is_catch_all),
        HirPattern::Struct { .. }
        | HirPattern::IntLiteral(_)
        | HirPattern::BoolLiteral(_)
        | HirPattern::CharLiteral(_)
        | HirPattern::StringLiteral { .. }
        | HirPattern::NullLiteral
        | HirPattern::IntRange { .. }
        | HirPattern::ConstEq { .. }
        | HirPattern::EnumVariant { .. }
        | HirPattern::Unsupported(_) => false,
    }
}

/// `true` when a pattern matches every value of `scrutinee_ty`: a root
/// wildcard / binding (via [`HirPattern::matches_any`]), an or-pattern with
/// at least one irrefutable branch — so `1 | _` is recognised as total — or
/// a struct pattern whose every listed field binds or ignores its value.
/// Kept separate from `matches_any` (a root-only primitive whose contract
/// is correct) so the descent into `Or` and `Struct` lives only in the
/// exhaustiveness logic.
///
/// The struct arm is judged against the scrutinee: lowering already refused
/// a pattern naming a class the scrutinee is not, so the only value the
/// pattern can miss is `null`, and a `Nullable` scrutinee keeps it
/// refutable. Its sub-patterns are judged against fields whose types this
/// walk does not hold, so only a root-level wildcard / binding counts —
/// a nested struct or or-pattern leaves the field refutable, which is the
/// safe direction (a redundant `_` arm, never a fall-through).
pub(super) fn pattern_is_irrefutable(pat: &HirPattern, scrutinee_ty: &HirType) -> bool {
    match pat {
        HirPattern::Wildcard | HirPattern::Binding(_) => true,
        HirPattern::Or(branches) => branches
            .iter()
            .any(|b| pattern_is_irrefutable(b, scrutinee_ty)),
        HirPattern::Struct { fields, .. } => {
            !matches!(scrutinee_ty, HirType::Nullable(_))
                && fields.iter().all(|(_, sub)| sub.matches_any())
        }
        // Enumerated, not wildcarded, for the same reason as
        // `collect_covered_variants`: a later pattern variant that can be
        // total must break this match rather than be read as refutable.
        HirPattern::IntLiteral(_)
        | HirPattern::BoolLiteral(_)
        | HirPattern::CharLiteral(_)
        | HirPattern::StringLiteral { .. }
        | HirPattern::NullLiteral
        | HirPattern::IntRange { .. }
        | HirPattern::ConstEq { .. }
        | HirPattern::EnumVariant { .. }
        | HirPattern::Unsupported(_) => false,
    }
}

/// `true` when sema can prove the arm list covers every value of
/// `scrutinee_ty`. Two cases pass:
///
/// 1. At least one arm is irrefutable — its pattern matches any value AND
///    there's no guard suppressing it: a `Wildcard` / bare `Binding`, an
///    `Or` with an irrefutable branch, or a `Struct` pattern whose listed
///    fields all bind or ignore, on a non-nullable scrutinee
///    (`pattern_is_irrefutable`).
/// 2. The scrutinee is `bool` and both literals (`true` / `false`)
///    appear unguarded across the arm set. Or-pattern branches are
///    flattened, and a `const bool` names its value whether it is a
///    function local (`const_bools`) or a module global (`globals`).
///
/// Anything else returns `false` and the caller emits a
/// `match_not_exhaustive` diagnostic. We deliberately don't try to
/// prove integer / class exhaustiveness — those would need
/// range-coverage / closed-set analysis well beyond the MVP.
pub(super) fn is_match_exhaustive(
    arms: &[HirMatchArm],
    scrutinee_ty: &HirType,
    const_bools: &HashMap<LocalId, bool>,
    globals: &[HirGlobal],
) -> bool {
    let irrefutable = |arm: &HirMatchArm| {
        arm.guard.is_none() && pattern_is_irrefutable(&arm.pattern, scrutinee_ty)
    };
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
            collect_bool_literals(
                &arm.pattern,
                const_bools,
                globals,
                &mut has_true,
                &mut has_false,
            );
        }
        return has_true && has_false;
    }
    false
}

/// For an enum scrutinee, the variant names not covered by any unguarded
/// arm (empty ⇒ exhaustive). `None` when the scrutinee isn't an enum — the
/// caller falls back to the generic non-exhaustive diagnostic. A guarded
/// arm never contributes coverage (its guard may reject the value).
pub(super) fn missing_enum_variants(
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
pub(super) fn pattern_covers_null(pat: &HirPattern) -> bool {
    match pat {
        HirPattern::NullLiteral | HirPattern::Wildcard | HirPattern::Binding(_) => true,
        HirPattern::Or(branches) => branches.iter().any(pattern_covers_null),
        // Enumerated like its siblings: a later pattern shape that can match
        // `null` must break this walk rather than read as not covering it.
        HirPattern::IntLiteral(_)
        | HirPattern::BoolLiteral(_)
        | HirPattern::CharLiteral(_)
        | HirPattern::StringLiteral { .. }
        | HirPattern::IntRange { .. }
        | HirPattern::ConstEq { .. }
        | HirPattern::Struct { .. }
        | HirPattern::EnumVariant { .. }
        | HirPattern::Unsupported(_) => false,
    }
}

/// Walk a pattern looking for `bool`-covering leaves (including those
/// inside an or-pattern). A `BoolLiteral` covers its value directly; a
/// `ConstEq` naming a `const bool` (`match b { YES => … }`) covers that
/// const's value. A function-local const carries its value in
/// `const_bools`; a module-level const lowers to a `Global` whose value
/// the pre-pass already evaluated into `HirGlobal::init`, so both forms
/// prove coverage the same way. Used by [`is_match_exhaustive`].
fn collect_bool_literals(
    pat: &HirPattern,
    const_bools: &HashMap<LocalId, bool>,
    globals: &[HirGlobal],
    has_true: &mut bool,
    has_false: &mut bool,
) {
    let mut cover = |value: bool| {
        if value {
            *has_true = true;
        } else {
            *has_false = true;
        }
    };
    match pat {
        HirPattern::BoolLiteral(b) => cover(*b),
        HirPattern::ConstEq { value, .. } => match &value.kind {
            HirExprKind::Local(id) => {
                if let Some(b) = const_bools.get(id) {
                    cover(*b);
                }
            }
            HirExprKind::Global(gid) => {
                if let Some(HirConstValue::Bool(b)) = globals.get(gid.0 as usize).map(|g| &g.init) {
                    cover(*b);
                }
            }
            _ => {}
        },
        HirPattern::Or(branches) => {
            for b in branches {
                collect_bool_literals(b, const_bools, globals, has_true, has_false);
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
