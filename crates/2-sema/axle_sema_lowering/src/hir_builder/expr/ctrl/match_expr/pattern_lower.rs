//! Pattern-lowering helpers for `match` expressions. The entry
//! [`convert_pattern`] dispatches on the AST `Pattern` shape and
//! delegates to the per-shape sub-converters
//! ([`convert_struct_pattern`], [`convert_or_pattern`],
//! [`convert_range_pattern`]). All hand the lowered `HirPattern`
//! back up to the orchestrator in [`super`].

use axle_diagnostics::Span;
use axle_hir_core::ids::{GlobalId, LocalId};
use axle_hir_core::ty::HirType;

use axle_ast::declaration::Mutability;
use axle_ast::expression::Expression as AstExpression;
use axle_ast::expression::ExpressionKind as AstKind;
use axle_ast::pattern::Pattern as AstPattern;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::pattern::HirPattern;

use super::pattern_variant::{bare_name_is_enum_variant, convert_variant_pattern};
use crate::error::msg::pattern as pat_msg;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::{access, convert_expression};
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::int_eval::limits;

/// Convert an AST pattern to a HIR pattern. A shape codegen does not lower
/// is refused here with a diagnostic and carried as
/// [`HirPattern::Unsupported`], which an errored program never hands to
/// codegen.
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
            // A comparable `const` is a constant-equality pattern, not a fresh
            // binding. A `string` const goes through `__stringEquals`, which
            // dereferences the scrutinee, so it carries a string-literal arm's
            // nullability stamp; the other types are one `icmp eq`.
            Some(value) => {
                let scrutinee_nullable = matches!(value.ty, HirType::String)
                    && string_scrutinee_nullability(scrutinee_ty) == Some(true);
                HirPattern::ConstEq {
                    value: Box::new(value),
                    scrutinee_nullable,
                }
            }
            // A bare name that is a nullary variant of the scrutinee's enum
            // (`match c { Red => … }`) matches the tag; as a binding it would be
            // an irrefutable catch-all making later arms unreachable.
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
            AstKind::IntLiteral(n) => int_literal_pattern(ctx, *n, scrutinee_ty, span),
            AstKind::BoolLiteral(b) => match scrutinee_ty {
                HirType::Bool | HirType::Error => HirPattern::BoolLiteral(*b),
                _ => literal_kind_mismatch(ctx, pat_msg::BOOL_LITERAL_KIND, scrutinee_ty, span),
            },
            AstKind::CharLiteral(c) => match scrutinee_ty {
                HirType::Char | HirType::Error => HirPattern::CharLiteral(*c),
                _ => literal_kind_mismatch(ctx, pat_msg::CHAR_LITERAL_KIND, scrutinee_ty, span),
            },
            AstKind::NullLiteral => {
                // A non-nullable scrutinee never equals `null`: the arm is dead,
                // refused here (E0001) instead of emitting an `is_null` that
                // cannot fire.
                if !matches!(scrutinee_ty, HirType::Nullable(_) | HirType::Error) {
                    let pretty = ctx.pretty_type(scrutinee_ty);
                    ctx.err(SemanticError::null_pattern_on_non_nullable(&pretty, span));
                    HirPattern::Unsupported(pat_msg::NULL_ON_NON_NULLABLE.to_string())
                } else {
                    HirPattern::NullLiteral
                }
            }
            AstKind::FloatLiteral(_) => {
                ctx.err(SemanticError::pattern_form_unsupported(
                    pat_msg::FLOAT_LITERAL,
                    span,
                ));
                HirPattern::Unsupported(pat_msg::FLOAT_LITERAL.to_string())
            }
            AstKind::StringLiteral(s) => {
                // Content equality against a `string`. Nullability is stamped here
                // because codegen sees the scrutinee untyped and `__stringEquals`
                // dereferences both operands.
                match string_scrutinee_nullability(scrutinee_ty) {
                    Some(scrutinee_nullable) => HirPattern::StringLiteral {
                        value: ctx.intern_string(s.clone()),
                        scrutinee_nullable,
                    },
                    None => {
                        let pretty = ctx.pretty_type(scrutinee_ty);
                        ctx.err(SemanticError::string_pattern_on_non_string(&pretty, span));
                        HirPattern::Unsupported(pat_msg::STRING_ON_NON_STRING.to_string())
                    }
                }
            }
            _ => {
                ctx.err(SemanticError::pattern_form_unsupported(
                    pat_msg::NON_LITERAL_EXPR,
                    span,
                ));
                HirPattern::Unsupported(pat_msg::NON_LITERAL_EXPR.to_string())
            }
        },
        AstPattern::Variant { name, bindings } => {
            convert_variant_pattern(ctx, name, bindings, scrutinee_ty, span)
        }
        AstPattern::Or(alternatives) => convert_or_pattern(ctx, alternatives, scrutinee_ty, span),
        AstPattern::Range {
            start,
            end,
            inclusive,
        } => convert_range_pattern(ctx, start, end, *inclusive, scrutinee_ty, span),
        AstPattern::Struct { name, fields } => {
            convert_struct_pattern(ctx, name, fields, scrutinee_ty, span)
        }
    }
}

/// An integer literal arm: one `icmp eq` against the scrutinee, so the
/// scrutinee is an integer and the literal fits its width. A literal that does
/// not fit would be truncated to it and match another value.
fn int_literal_pattern(
    ctx: &mut LowerCtx,
    value: i128,
    scrutinee_ty: &HirType,
    span: Span,
) -> HirPattern {
    if matches!(scrutinee_ty, HirType::Error) {
        return HirPattern::IntLiteral(value);
    }
    if !scrutinee_ty.is_integer() {
        return literal_kind_mismatch(ctx, pat_msg::INT_LITERAL_KIND, scrutinee_ty, span);
    }
    if let Some(range) = limits::signed_range_of(scrutinee_ty) {
        if value < range.0 || value > range.1 {
            ctx.err(SemanticError::int_literal_out_of_range(
                value,
                scrutinee_ty,
                range,
                span,
            ));
        }
    }
    HirPattern::IntLiteral(value)
}

/// Refuse a literal arm whose kind the scrutinee's type does not take: the
/// comparison would have no operand of that kind to compare.
fn literal_kind_mismatch(
    ctx: &mut LowerCtx,
    literal: &'static str,
    scrutinee_ty: &HirType,
    span: Span,
) -> HirPattern {
    let pretty = ctx.pretty_type(scrutinee_ty);
    ctx.err(SemanticError::literal_pattern_kind_mismatch(
        literal, &pretty, span,
    ));
    HirPattern::Unsupported(literal.to_string())
}

/// Declare a fresh pattern binding: allocate a `LocalId`, register it in
/// the current scope under `name` (so the arm body resolves references to
/// it) and push it onto `current_locals` at `ty`. The single point for the
/// root-`Binding` and payload-binder allocation triple — a binding shape
/// change (extra scope bookkeeping, a new `HirLocal` field) lands once.
pub(super) fn declare_pattern_local(
    ctx: &mut LowerCtx,
    name: &str,
    ty: HirType,
    mutability: Mutability,
    span: Span,
) -> LocalId {
    ctx.refuse_parameter_name(name, span);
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

/// If `name` (in pattern position) names a **file-scope constant** of a type an
/// arm can compare — an integer, `bool`, `char`, or `string` — return its value
/// as a HIR expression. The caller turns that into a [`HirPattern::ConstEq`].
///
/// Returns `None` — so the caller keeps the binding behaviour — when a local or
/// a parameter of that name is in scope, when no constant declares it (a
/// genuine new binding), or when its type has no equality an arm can emit
/// (`float`, a class, …).
///
/// Only the file scope compares: immutability is what a `let` binding already
/// has, so it cannot separate "a name that denotes a constant" from "the arm's
/// own name". Reading an immutable local as a comparison would turn
/// `match x { n => … }` into a compare against whatever `n` holds at that point,
/// which never binds and flags the arms below it unreachable — the silent wrong
/// answer the `string` case above was.
///
/// `string` belongs in that set for the same reason the others do, and
/// its absence was not a limitation but a silent wrong answer: a
/// `const START : string` named in pattern position became a *fresh
/// binding*, which is irrefutable, so `match cmd { START => … }` took
/// that arm for every input and flagged nothing.
fn const_value_ref(ctx: &mut LowerCtx, name: &str, span: Span) -> Option<HirExpr> {
    // A name the arm's own scope binds is the arm's own, shadowing whatever the
    // file declares.
    if ctx.fn_ctx.scope.lookup(name).is_some() {
        return None;
    }
    let (gid, ty): (GlobalId, HirType) = {
        let (gid, ty) = ctx.naming.ids.lookup_global(name)?;
        (gid, ty.clone())
    };
    let value = ctx.make_expr(span, ty, HirExprKind::Global(gid));
    let comparable = value.ty.is_integer()
        || value.ty.is_bool()
        || matches!(value.ty, HirType::Char | HirType::String);
    comparable.then_some(value)
}

/// Whether a string literal pattern may face `scrutinee_ty`, and if so
/// whether the scrutinee can be absent.
///
/// `Some(false)` — a bare `string`, never null by construction.
/// `Some(true)` — `string | null`; codegen guards the content compare
/// behind a present check, because `__stringEquals` dereferences both
/// operands. `HirType::Error` answers `Some(false)` so an upstream
/// failure does not raise a second, derived diagnostic here.
/// `None` — any other scrutinee: the arm cannot match and the caller
/// raises E0001.
fn string_scrutinee_nullability(scrutinee_ty: &HirType) -> Option<bool> {
    match scrutinee_ty {
        HirType::String | HirType::Error => Some(false),
        HirType::Nullable(inner) => matches!(**inner, HirType::String).then_some(true),
        _ => None,
    }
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
        | HirPattern::StringLiteral { .. }
        | HirPattern::NullLiteral
        | HirPattern::IntRange { .. }
        | HirPattern::ConstEq { .. }
        | HirPattern::Unsupported(_) => false,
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
    // Each listed field is read through the scrutinee's **address**; a
    // value-type scrutinee has none, and codegen's only answer is an internal
    // error. An empty field list reads nothing and stays legal.
    if !fields.is_empty() && !ctx.program.is_pointer_represented(scrutinee_ty) {
        let actual = ctx.pretty_type(scrutinee_ty);
        ctx.err(SemanticError::struct_pattern_scrutinee_is_a_value(
            &actual, span,
        ));
        return HirPattern::Unsupported(pat_msg::STRUCT_SCRUTINEE_IS_A_VALUE.to_string());
    }
    let mut hir_fields = Vec::with_capacity(fields.len());
    for (field_name, sub) in fields {
        let Some((idx, field_ty)) = access::lookup_field(ctx, class_id, field_name, span) else {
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
/// Both bounds are arbitrary HIR expressions — codegen evaluates them at the
/// match site, so a named constant or a local works as well as a literal.
///
/// Codegen lowers the arm to `scrut >= lo && scrut <[=] hi` over the
/// **scrutinee's** integer type, so all three of scrutinee, `lo` and `hi` must
/// lower to an integer. Each is checked here and each raises a typed
/// diagnostic: an `Unsupported` with no diagnostic is a program `axle check`
/// calls clean and `axle build` fails on, in codegen's words rather than the
/// language's.
fn convert_range_pattern(
    ctx: &mut LowerCtx,
    start: &AstExpression,
    end: &AstExpression,
    inclusive: bool,
    scrutinee_ty: &HirType,
    span: Span,
) -> HirPattern {
    if !is_int_comparable(scrutinee_ty) {
        let pretty = ctx.pretty_type(scrutinee_ty);
        ctx.err(SemanticError::range_pattern_on_non_integer(&pretty, span));
        return HirPattern::Unsupported(pat_msg::RANGE_ON_NON_INTEGER.to_string());
    }
    let lo = convert_expression(ctx, start);
    let hi = convert_expression(ctx, end);
    if !is_int_comparable(&lo.ty) {
        let pretty = ctx.pretty_type(&lo.ty);
        ctx.err(SemanticError::range_pattern_bound_not_integer(
            &pretty, start.span,
        ));
        return HirPattern::Unsupported(pat_msg::RANGE_LO_NOT_ORDERED.to_string());
    }
    if !is_int_comparable(&hi.ty) {
        let pretty = ctx.pretty_type(&hi.ty);
        ctx.err(SemanticError::range_pattern_bound_not_integer(
            &pretty, end.span,
        ));
        return HirPattern::Unsupported(pat_msg::RANGE_HI_NOT_ORDERED.to_string());
    }
    // `'a'..9` compares a codepoint against a number. Both spellings
    // lower to `i32`, so codegen would emit a comparison that runs and
    // means nothing; the mismatch is only visible here.
    let char_lo = matches!(lo.ty, HirType::Char);
    let char_hi = matches!(hi.ty, HirType::Char);
    if char_lo != char_hi && !matches!(lo.ty, HirType::Error) && !matches!(hi.ty, HirType::Error) {
        let (lo_pretty, hi_pretty) = (ctx.pretty_type(&lo.ty), ctx.pretty_type(&hi.ty));
        ctx.err(SemanticError::range_pattern_bound_mismatch(
            &lo_pretty, &hi_pretty, end.span,
        ));
        return HirPattern::Unsupported(pat_msg::RANGE_BOUNDS_MIXED.to_string());
    }
    HirPattern::IntRange {
        lo: Box::new(lo),
        hi: Box::new(hi),
        inclusive,
    }
}

/// Whether a value of this type lowers to an integer codegen can `icmp`
/// against a range's two bounds — an integer, a `char` (a codepoint), or
/// `Error` (an upstream diagnostic already fired; a second, derived one
/// here would only add noise).
///
/// Float is **not** in the set, and the exclusion is the point: `f64` is
/// numeric and ordered, so a float bound reads as a legitimate range and
/// lowers to an `IntRange` whose bounds codegen then cannot materialise as
/// integers — an internal error at build time on a program sema accepted.
fn is_int_comparable(ty: &HirType) -> bool {
    ty.is_integer() || matches!(ty, HirType::Char | HirType::Error)
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::TypeId;

    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;
    use axle_hir::program::{HirEnumVariant, HirTypeDef};

    use super::*;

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
    fn binding_naming_a_global_const_lowers_to_const_eq() {
        // A **file-scope** `const SPACE : i32` — a pattern naming it is a
        // comparison, and the arm keeps its later arms reachable.
        let mut ctx = LowerCtx::new();
        ctx.naming
            .ids
            .insert_global("SPACE".into(), GlobalId::new(0), HirType::I32);
        let p = AstPattern::Binding("SPACE".into());
        let hir = convert_pattern(&mut ctx, &p, &HirType::I32, sp());
        assert!(
            matches!(hir, HirPattern::ConstEq { .. }),
            "a file-scope constant in pattern position is a comparison, got {hir:?}"
        );
    }

    #[test]
    fn binding_naming_a_local_stays_a_binding() {
        // A name the arm's own scope binds is the arm's own, however immutable
        // it is: `let` is immutable by default, so keying the comparison on
        // mutability would turn `match x { n => … }` into a compare against
        // whatever `n` held, silently, for every immutable `n` in scope.
        let mut ctx = LowerCtx::new();
        let id = ctx.alloc_local_id();
        ctx.fn_ctx.scope.declare(
            "SPACE".into(),
            Symbol {
                kind: SymbolKind::Local(id),
                ty: HirType::I32,
                mutability: Mutability::Immutable,
            },
        );
        let p = AstPattern::Binding("SPACE".into());
        let hir = convert_pattern(&mut ctx, &p, &HirType::I32, sp());
        assert!(
            matches!(hir, HirPattern::Binding(_)),
            "a local name in pattern position binds, got {hir:?}"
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
