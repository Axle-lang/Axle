//! Enum-variant pattern lowering for `match` expressions.
//!
//! Entry: [`convert_variant_pattern`], reached from
//! [`super::pattern_lower::convert_pattern`] for an explicit
//! `Some(x)` / `Color::Red` pattern and for a bare name
//! [`bare_name_is_enum_variant`] recognises as a variant of the
//! scrutinee's enum. Exit: a `HirPattern::EnumVariant` carrying the
//! stamped `discriminant` codegen compares the tag against, plus a
//! fresh local per payload binder.
//!
//! The variant is always resolved against the **scrutinee's** enum: a
//! qualified prefix names an enum but does not select one, so taking
//! the prefix as the source of truth would let `Other::Red` stamp a
//! discriminant from a different enum than the tag codegen loads.
//!
//! [`enum_def`] and [`peel_user_id`] live here rather than beside the
//! dispatcher because the exhaustiveness check in [`super`] resolves
//! the same enum the same way, and one resolution is what keeps the
//! covered-variant set and the stamped discriminants in agreement.

use axle_ast::Mutability;
use axle_diagnostics::Span;
use axle_hir::{HirEnumVariant, HirPattern, HirType, HirTypeDef, LocalId, TypeId};

use super::pattern_lower::declare_pattern_local;
use crate::error::msg::pattern as pat_msg;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// Peel `Nullable` wrappers down to a `User(TypeId)` candidate — the
/// enum a variant pattern matches against. Non-user shapes yield `None`.
pub(super) fn peel_user_id(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::User(id) => Some(*id),
        HirType::Nullable(inner) => peel_user_id(inner),
        _ => None,
    }
}

/// The `(name, variants)` of the enum registered at `id`, or `None` when
/// `id` is not an enum. Indexed lookup — `program.types` is ordered by
/// `TypeId` (`push_type` mints ids in registration order), so slot `id.0`
/// is that type's definition. Shared by the variant-pattern lowerer and
/// the exhaustiveness check so both resolve the enum the same way.
pub(super) fn enum_def(ctx: &LowerCtx, id: TypeId) -> Option<(&str, &[HirEnumVariant])> {
    match ctx.program.types.get(id.0 as usize) {
        Some((_, HirTypeDef::Enum { name, variants, .. })) => Some((name, variants)),
        _ => None,
    }
}

/// `true` when the bare pattern name (`Red`, or `Color::Red`) selects a
/// variant of the scrutinee's enum — the signal that routes it to the
/// variant path instead of a fresh binding.
pub(super) fn bare_name_is_enum_variant(
    ctx: &LowerCtx,
    name: &str,
    scrutinee_ty: &HirType,
) -> bool {
    let variant = name.rsplit("::").next().unwrap_or(name);
    peel_user_id(scrutinee_ty)
        .and_then(|id| enum_def(ctx, id))
        .is_some_and(|(_, variants)| variants.iter().any(|v| v.name == variant))
}

/// Lower an enum-variant pattern (`Color::Red`, or bare `Red` inferred from
/// the scrutinee, or a payload-binding `Some(x)`). Resolves the variant
/// against the **scrutinee's** enum so the stamped `discriminant` always
/// matches the tag codegen will compare — a qualified prefix only names the
/// enum, the scrutinee is the source of truth. Payload binders are declared
/// as locals at their field types by [`bind_payload_locals`].
pub(super) fn convert_variant_pattern(
    ctx: &mut LowerCtx,
    name: &str,
    bindings: &[String],
    scrutinee_ty: &HirType,
    span: Span,
) -> HirPattern {
    // An already-errored scrutinee carries no usable enum — stay quiet.
    if matches!(scrutinee_ty, HirType::Error) {
        return HirPattern::Unsupported(pat_msg::VARIANT.to_string());
    }
    // Snapshot the scrutinee enum's (name, [(variant, discriminant, fields)])
    // under an immutable borrow, then drop it before any `ctx.err` (which
    // needs `&mut`). A non-enum scrutinee can't carry a variant pattern.
    let snapshot = peel_user_id(scrutinee_ty).and_then(|id| {
        enum_def(ctx, id).map(|(enum_name, variants)| {
            (
                id,
                enum_name.to_string(),
                variants
                    .iter()
                    .map(|v| (v.name.clone(), v.discriminant, v.fields.clone()))
                    .collect::<Vec<_>>(),
            )
        })
    });
    let Some((enum_id, enum_name, variants)) = snapshot else {
        let pretty = ctx.pretty_type(scrutinee_ty);
        ctx.err(SemanticError::variant_pattern_on_non_enum(&pretty, span));
        return HirPattern::Unsupported(pat_msg::VARIANT.to_string());
    };
    // `Enum::Variant` or bare `Variant` — the scrutinee fixes the enum, so
    // only the final segment selects the variant.
    let variant_name = name.rsplit("::").next().unwrap_or(name);
    let Some((idx, (_, discriminant, field_tys))) = variants
        .iter()
        .enumerate()
        .find(|(_, (n, _, _))| n == variant_name)
    else {
        ctx.err(SemanticError::unknown_enum_variant(
            &enum_name,
            variant_name,
            span,
        ));
        return HirPattern::Unsupported(pat_msg::VARIANT.to_string());
    };
    // A binding list must match the variant's field count (a nullary
    // variant binds nothing; `Some(x)` binds its one field).
    if !bindings.is_empty() && bindings.len() != field_tys.len() {
        ctx.err(SemanticError::variant_pattern_arity(
            &enum_name,
            variant_name,
            field_tys.len(),
            bindings.len(),
            span,
        ));
        return HirPattern::Unsupported(pat_msg::VARIANT.to_string());
    }
    let hir_bindings = bind_payload_locals(ctx, bindings, field_tys, span);
    HirPattern::EnumVariant {
        enum_ty: enum_id,
        variant_index: idx as u32,
        discriminant: *discriminant,
        bindings: hir_bindings,
    }
}

/// Allocate a fresh local for each payload binder, declared at its field's
/// type so the arm body resolves references to it — mirrors the
/// `AstPattern::Binding` allocation. Returns `(field_index, local)` pairs.
fn bind_payload_locals(
    ctx: &mut LowerCtx,
    bindings: &[String],
    field_tys: &[HirType],
    span: Span,
) -> Vec<(u32, LocalId)> {
    bindings
        .iter()
        .zip(field_tys)
        .enumerate()
        .map(|(i, (bind_name, field_ty))| {
            let local =
                declare_pattern_local(ctx, bind_name, field_ty.clone(), Mutability::Mutable, span);
            (i as u32, local)
        })
        .collect()
}
