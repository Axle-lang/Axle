//! Pattern-lowering helpers for `match` expressions. The entry
//! [`convert_pattern`] dispatches on the AST `Pattern` shape and
//! delegates to the per-shape sub-converters
//! ([`convert_struct_pattern`], [`convert_or_pattern`],
//! [`convert_range_pattern`]). All hand the lowered `HirPattern`
//! back up to the orchestrator in [`super`].

use crate::error::msg::pattern as pat_msg;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::access;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use axle_ast::expression::ExpressionKind as AstKind;
use axle_ast::pattern::Pattern as AstPattern;
use axle_ast::Expression as AstExpression;
use axle_ast::Mutability;
use axle_diagnostics::Span;
use axle_hir::{
    GlobalId, HirEnumVariant, HirExpr, HirExprKind, HirPattern, HirType, HirTypeDef, LocalId,
    TypeId,
};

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
        AstPattern::Binding(name) => match const_value_ref(ctx, name, span) {
            // A pattern identifier that resolves to a `const` (local /
            // param / global) of a comparable type is a constant-equality
            // pattern, not a fresh binding — the `c == CONST` the source
            // `if`-chain spelled out. Any other name stays a binding.
            Some(value) => HirPattern::ConstEq {
                value: Box::new(value),
            },
            // A bare name that names a nullary variant of the scrutinee's
            // enum (`match c { Red => … }`) is a variant pattern, not a
            // fresh binding: routed to `convert_variant_pattern` so it
            // matches the tag. Otherwise it would become an irrefutable
            // catch-all that mis-flags every later arm unreachable.
            None if bare_name_is_enum_variant(ctx, name, scrutinee_ty) => {
                convert_variant_pattern(ctx, name, &[], scrutinee_ty, span)
            }
            None => {
                let local = declare_pattern_local(
                    ctx,
                    name,
                    scrutinee_ty.clone(),
                    Mutability::Mutable,
                    span,
                );
                HirPattern::Binding(local)
            }
        },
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
                    HirPattern::Unsupported(pat_msg::NULL_ON_NON_NULLABLE.to_string())
                } else {
                    HirPattern::NullLiteral
                }
            }
            AstKind::FloatLiteral(_) => HirPattern::Unsupported(pat_msg::FLOAT_LITERAL.to_string()),
            AstKind::StringLiteral(_) => {
                HirPattern::Unsupported(pat_msg::STRING_LITERAL.to_string())
            }
            _ => HirPattern::Unsupported(pat_msg::NON_LITERAL_EXPR.to_string()),
        },
        AstPattern::Variant { name, bindings } => {
            convert_variant_pattern(ctx, name, bindings, scrutinee_ty, span)
        }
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

/// Declare a fresh pattern binding: allocate a `LocalId`, register it in
/// the current scope under `name` (so the arm body resolves references to
/// it) and push it onto `current_locals` at `ty`. The single point for the
/// root-`Binding` and payload-binder allocation triple — a binding shape
/// change (extra scope bookkeeping, a new `HirLocal` field) lands once.
fn declare_pattern_local(
    ctx: &mut LowerCtx,
    name: &str,
    ty: HirType,
    mutability: Mutability,
    span: Span,
) -> LocalId {
    let local = ctx.alloc_local_id();
    ctx.fn_ctx.scope.declare(
        name.to_string(),
        Symbol {
            kind: SymbolKind::Local(local),
            ty: ty.clone(),
            mutability,
        },
    );
    ctx.push_local(local, name, ty, span);
    local
}

/// If `name` (in pattern position) resolves to a `const` of a type that
/// codegen can compare with `icmp eq` — an integer, `bool`, or `char` —
/// return its value as a HIR expression (a `Local` / `Param` / `Global`
/// reference). The caller turns that into a [`HirPattern::ConstEq`].
///
/// Returns `None` — so the caller keeps the current binding behaviour —
/// when the name is a mutable binding, an unknown name (a genuine new
/// binding), or a `const` of a non-comparable type (`string` / `float`,
/// which were valid binding names before and stay bindings). Restricting
/// to immutable consts is what stops a mutable `let`/`var` from being
/// silently turned into a comparison.
fn const_value_ref(ctx: &mut LowerCtx, name: &str, span: Span) -> Option<HirExpr> {
    let value = match ctx.fn_ctx.scope.lookup(name).cloned() {
        Some(sym) => {
            if sym.mutability != Mutability::Const {
                return None;
            }
            let kind = match sym.kind {
                SymbolKind::Local(id) => HirExprKind::Local(id),
                SymbolKind::Param(id) => HirExprKind::Param(id),
            };
            ctx.make_expr(span, sym.ty, kind)
        }
        None => {
            let (gid, ty): (GlobalId, HirType) = {
                let (gid, ty) = ctx.naming.ids.lookup_global(name)?;
                (gid, ty.clone())
            };
            ctx.make_expr(span, ty, HirExprKind::Global(gid))
        }
    };
    let comparable =
        value.ty.is_integer() || value.ty.is_bool() || matches!(value.ty, HirType::Char);
    comparable.then_some(value)
}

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
fn bare_name_is_enum_variant(ctx: &LowerCtx, name: &str, scrutinee_ty: &HirType) -> bool {
    let variant = name.rsplit("::").next().unwrap_or(name);
    peel_user_id(scrutinee_ty)
        .and_then(|id| enum_def(ctx, id))
        .is_some_and(|(_, variants)| variants.iter().any(|v| v.name == variant))
}

/// `true` when a pattern introduces any binding — a root `Binding`, a
/// payload-binding `EnumVariant`, or a `Struct` / `Or` whose sub-patterns
/// bind. An or-pattern branch that binds cannot be lowered: the sibling
/// branches never initialise the same locals, so a value matched on
/// another branch would read an uninitialised slot (a garbage pointer for
/// a heap payload — a segfault). Used by [`convert_or_pattern`] to reject
/// such a branch before it reaches codegen.
fn pattern_binds(pat: &HirPattern) -> bool {
    match pat {
        HirPattern::Binding(_) => true,
        HirPattern::EnumVariant { bindings, .. } => !bindings.is_empty(),
        HirPattern::Struct { fields, .. } => fields.iter().any(|(_, sub)| pattern_binds(sub)),
        HirPattern::Or(branches) => branches.iter().any(pattern_binds),
        HirPattern::Wildcard
        | HirPattern::IntLiteral(_)
        | HirPattern::BoolLiteral(_)
        | HirPattern::CharLiteral(_)
        | HirPattern::NullLiteral
        | HirPattern::IntRange { .. }
        | HirPattern::ConstEq { .. }
        | HirPattern::Unsupported(_) => false,
    }
}

/// Lower an enum-variant pattern (`Color::Red`, or bare `Red` inferred from
/// the scrutinee, or a payload-binding `Some(x)`). Resolves the variant
/// against the **scrutinee's** enum so the stamped `discriminant` always
/// matches the tag codegen will compare — a qualified prefix only names the
/// enum, the scrutinee is the source of truth. Payload binders are declared
/// as locals at their field types by [`bind_payload_locals`].
fn convert_variant_pattern(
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
        return HirPattern::Unsupported(pat_msg::STRUCT_UNKNOWN_TYPE.to_string());
    };
    // Scrutinee must peel down to the same class id; otherwise the
    // pattern can never match. Without RTTI we can't check at
    // runtime, so a static mismatch is a hard error.
    let scrutinee_class = scrutinee_ty.peel_class_id();
    if scrutinee_class != Some(class_id) {
        let actual = ctx.pretty_type(scrutinee_ty);
        ctx.err(SemanticError::struct_pattern_type_mismatch(
            name, &actual, span,
        ));
        return HirPattern::Unsupported(pat_msg::STRUCT_TYPE_MISMATCH.to_string());
    }
    let mut hir_fields = Vec::with_capacity(fields.len());
    for (field_name, sub) in fields {
        let Some((idx, field_ty)) = access::lookup_field(ctx, class_id, field_name) else {
            ctx.err(SemanticError::field_not_found(
                &ctx.pretty_type_id(class_id),
                field_name,
                span,
            ));
            return HirPattern::Unsupported(pat_msg::STRUCT_UNKNOWN_FIELD.to_string());
        };
        let sub_hir = convert_pattern(ctx, sub, &field_ty, span);
        hir_fields.push((idx, sub_hir));
    }
    HirPattern::Struct {
        class_id,
        fields: hir_fields,
    }
}

/// Lower an or-pattern (`a | b | c`) to its HIR form. Each branch is
/// lowered independently; a branch that introduces **any** binding —
/// including one nested in an `EnumVariant` (`Some(x) | None`) or `Struct`
/// sub-pattern — is rejected. The sibling branches never initialise those
/// locals, so a value matched on another branch would read an
/// uninitialised slot (a garbage pointer for a heap payload → segfault),
/// which [`pattern_binds`] catches recursively before the branch reaches
/// codegen.
fn convert_or_pattern(
    ctx: &mut LowerCtx,
    alternatives: &[AstPattern],
    scrutinee_ty: &HirType,
    span: Span,
) -> HirPattern {
    let mut hir_branches = Vec::with_capacity(alternatives.len());
    for alt in alternatives {
        let sub = convert_pattern(ctx, alt, scrutinee_ty, span);
        if pattern_binds(&sub) {
            // Typed diagnostic first (so the sema stage rejects it); the
            // `Unsupported` payload is the defence-in-depth codegen tag.
            ctx.err(SemanticError::or_pattern_binding(span));
            return HirPattern::Unsupported(pat_msg::OR_BINDING.to_string());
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
        return HirPattern::Unsupported(pat_msg::RANGE_LO_NOT_NUMERIC.to_string());
    }
    if !hi.ty.is_numeric() && !matches!(hi.ty, HirType::Error) {
        return HirPattern::Unsupported(pat_msg::RANGE_HI_NOT_NUMERIC.to_string());
    }
    HirPattern::IntRange {
        lo: Box::new(lo),
        hi: Box::new(hi),
        inclusive,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId};
    use axle_hir::{HirEnumVariant, HirTypeDef};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn lit(k: ExpressionKind) -> Expression {
        Expression::new(k, sp(), NodeId::new(0))
    }

    /// Register a single-variant enum `Opt { Some(i32) }` and return its id.
    fn seed_enum(ctx: &mut LowerCtx) -> TypeId {
        ctx.program.push_type(HirTypeDef::Enum {
            name: "Opt".into(),
            backing: HirType::I32,
            implements: Vec::new(),
            methods: Vec::new(),
            variants: vec![HirEnumVariant {
                name: "Some".into(),
                fields: vec![HirType::I32],
                discriminant: 0,
                span: sp(),
            }],
            span: sp(),
        })
    }

    #[test]
    fn binding_naming_a_const_lowers_to_const_eq() {
        let mut ctx = LowerCtx::new();
        // `const SPACE : i32` in scope — a pattern naming it is a comparison.
        let id = ctx.alloc_local_id();
        ctx.fn_ctx.scope.declare(
            "SPACE".into(),
            Symbol {
                kind: SymbolKind::Local(id),
                ty: HirType::I32,
                mutability: Mutability::Const,
            },
        );
        let p = AstPattern::Binding("SPACE".into());
        let hir = convert_pattern(&mut ctx, &p, &HirType::I32, sp());
        assert!(
            matches!(hir, HirPattern::ConstEq { .. }),
            "a const name in pattern position is a constant comparison, got {hir:?}"
        );
    }

    #[test]
    fn binding_naming_a_plain_name_stays_a_binding() {
        let mut ctx = LowerCtx::new();
        // No const of this name in scope → a fresh binding, as before.
        let p = AstPattern::Binding("fresh".into());
        let hir = convert_pattern(&mut ctx, &p, &HirType::I32, sp());
        assert!(
            matches!(hir, HirPattern::Binding(_)),
            "an unbound name introduces a binding, got {hir:?}"
        );
    }

    #[test]
    fn variant_pattern_arity_mismatch_errors() {
        let mut ctx = LowerCtx::new();
        let id = seed_enum(&mut ctx);
        // `Some(a, b)` binds two payloads on a one-field variant.
        let p = AstPattern::Variant {
            name: "Some".into(),
            bindings: vec!["a".into(), "b".into()],
        };
        let hir = convert_pattern(&mut ctx, &p, &HirType::User(id), sp());
        assert!(matches!(hir, HirPattern::Unsupported(_)));
        assert!(!ctx.errors.is_empty(), "arity mismatch must diagnose");
    }

    #[test]
    fn variant_pattern_unknown_variant_errors() {
        let mut ctx = LowerCtx::new();
        let id = seed_enum(&mut ctx);
        let p = AstPattern::Variant {
            name: "None".into(),
            bindings: vec![],
        };
        let hir = convert_pattern(&mut ctx, &p, &HirType::User(id), sp());
        assert!(matches!(hir, HirPattern::Unsupported(_)));
        assert!(!ctx.errors.is_empty(), "unknown variant must diagnose");
    }

    #[test]
    fn null_pattern_on_non_nullable_errors() {
        let mut ctx = LowerCtx::new();
        // `match n { null => … }` on a non-nullable `i32` scrutinee.
        let p = AstPattern::Literal(lit(ExpressionKind::NullLiteral));
        let hir = convert_pattern(&mut ctx, &p, &HirType::I32, sp());
        assert!(matches!(hir, HirPattern::Unsupported(_)));
        assert_eq!(
            ctx.errors.len(),
            1,
            "null on a non-nullable scrutinee must emit exactly one diagnostic"
        );
    }

    #[test]
    fn range_pattern_non_numeric_bound_unsupported() {
        let mut ctx = LowerCtx::new();
        // `"a".."z"` — string bounds are non-numeric.
        let p = AstPattern::Range {
            start: lit(ExpressionKind::StringLiteral("a".into())),
            end: lit(ExpressionKind::StringLiteral("z".into())),
            inclusive: false,
        };
        let hir = convert_pattern(&mut ctx, &p, &HirType::I32, sp());
        assert!(
            matches!(hir, HirPattern::Unsupported(_)),
            "a non-numeric range bound must lower to Unsupported, got {:?}",
            hir
        );
    }

    #[test]
    fn struct_pattern_unknown_type_errors() {
        let mut ctx = LowerCtx::new();
        // `Ghost { }` — no type of that name is registered.
        let p = AstPattern::Struct {
            name: "Ghost".into(),
            fields: vec![],
        };
        let hir = convert_pattern(&mut ctx, &p, &HirType::I32, sp());
        assert!(matches!(hir, HirPattern::Unsupported(_)));
        assert!(!ctx.errors.is_empty(), "unknown struct type must diagnose");
    }

    #[test]
    fn struct_pattern_scrutinee_type_mismatch_errors() {
        let mut ctx = LowerCtx::new();
        // `Point { }` against an `i32` scrutinee — the pattern can never
        // match, so the static mismatch is a hard error.
        ctx.naming.ids.insert_type("Point".into(), TypeId::new(3));
        let p = AstPattern::Struct {
            name: "Point".into(),
            fields: vec![],
        };
        let hir = convert_pattern(&mut ctx, &p, &HirType::I32, sp());
        assert!(matches!(hir, HirPattern::Unsupported(_)));
        assert!(
            !ctx.errors.is_empty(),
            "a struct pattern on a non-matching scrutinee must diagnose"
        );
    }

    #[test]
    fn null_pattern_on_nullable_is_accepted() {
        // Happy path: `null` against a `Nullable<i32>` scrutinee lowers
        // cleanly with no diagnostic.
        let mut ctx = LowerCtx::new();
        let p = AstPattern::Literal(lit(ExpressionKind::NullLiteral));
        let hir = convert_pattern(
            &mut ctx,
            &p,
            &HirType::Nullable(Box::new(HirType::I32)),
            sp(),
        );
        assert!(matches!(hir, HirPattern::NullLiteral));
        assert!(ctx.errors.is_empty());
    }
}
