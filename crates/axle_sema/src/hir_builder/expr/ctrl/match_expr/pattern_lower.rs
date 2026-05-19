//! Pattern-lowering helpers for `match` expressions. The entry
//! [`convert_pattern`] dispatches on the AST `Pattern` shape and
//! delegates to the per-shape sub-converters
//! ([`convert_struct_pattern`], [`convert_or_pattern`],
//! [`convert_range_pattern`]). All hand the lowered `HirPattern`
//! back up to the orchestrator in [`super`].

use super::super::super::super::ctx::LowerCtx;
use super::super::super::super::scope::{Symbol, SymbolKind};
use super::super::super::convert_expression;
use crate::error::msg::pattern as pat_msg;
use crate::error::SemanticError;
use axle_ast::expression::ExpressionKind as AstKind;
use axle_ast::pattern::Pattern as AstPattern;
use axle_ast::Expression as AstExpression;
use axle_ast::Mutability;
use axle_diagnostics::Span;
use axle_hir::{HirLocal, HirPattern, HirType};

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
pub(super) fn convert_pattern(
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
                owns_ffi_string: false,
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
    let scrutinee_class = super::super::super::access::receiver_type_id(scrutinee_ty);
    if scrutinee_class != Some(class_id) {
        let actual = ctx.pretty_type(scrutinee_ty);
        ctx.err(SemanticError::struct_pattern_type_mismatch(
            name, &actual, span,
        ));
        return HirPattern::Unsupported(pat_msg::STRUCT_TYPE_MISMATCH);
    }
    let mut hir_fields = Vec::with_capacity(fields.len());
    for (field_name, sub) in fields {
        let Some((idx, field_ty)) =
            super::super::super::access::lookup_field(ctx, class_id, field_name)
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
