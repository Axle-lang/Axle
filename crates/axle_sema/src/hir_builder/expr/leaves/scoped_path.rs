//! `Namespace::name` — enum variant or associated constant access.
//!
//! The AST stores the namespace as a free-form `Expression`; HIR
//! requires a `TypeId` so codegen can do a static table lookup.
//! Only bare-identifier namespaces are resolvable today — richer
//! paths emit a diagnostic.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType, HirTypeDef, TypeId};

pub(crate) fn check(
    ctx: &mut LowerCtx,
    namespace: &AstExpression,
    name: &str,
    span: Span,
) -> HirExpr {
    // Typical shape is `Color::Red` — a bare `Identifier` holding the
    // enum / class name, resolved (or synthesised) by `resolve_namespace`.
    // On miss we return `HirExpr::Error` rather than a sentinel `TypeId(0)`.
    let Some(ns_id) = resolve_namespace(ctx, namespace) else {
        return ctx.make_error(span, HirType::Unit);
    };
    // A payload-bearing enum's value is the `{ tag, storage }` union, so
    // even a nullary variant must lower to `EnumCtor` (codegen builds the
    // struct). A payload-free enum stays a bare-tag `ScopedPath`.
    if let Some((variant_index, discriminant, arity, enum_name)) =
        payload_enum_variant(ctx, ns_id, name)
    {
        if arity > 0 {
            // `Color::Mixed` referenced without arguments — it needs a
            // payload; there is no constructor-as-value form.
            ctx.err(SemanticError::enum_ctor_arity(
                &enum_name, name, arity, 0, span,
            ));
            return ctx.make_error(span, HirType::User(ns_id));
        }
        return ctx.make_expr(
            span,
            HirType::User(ns_id),
            HirExprKind::EnumCtor {
                enum_ty: ns_id,
                variant_index,
                discriminant,
                payload: Vec::new(),
            },
        );
    }
    // A payload-free enum's variant lowers to a bare-tag `ScopedPath`.
    // When `ns_id` is an enum, `name` must be a real variant; a typo
    // like `Color::NotAVariant` would otherwise reach codegen as
    // well-typed-but-wrong HIR. The bare `ScopedPath` is reserved for
    // genuine non-enum namespaces (associated-constant access).
    if let Some(enum_name) = enum_name_if_missing_variant(ctx, ns_id, name) {
        ctx.err(SemanticError::unknown_enum_variant(&enum_name, name, span));
        return ctx.make_error(span, HirType::User(ns_id));
    }
    ctx.make_expr(
        span,
        HirType::User(ns_id),
        HirExprKind::ScopedPath {
            namespace: ns_id,
            name: name.to_string(),
        },
    )
}

/// Resolve the namespace of a `Namespace::name` path to its `TypeId`.
///
/// A bare identifier is looked up in the type table; a cross-module stdlib
/// enum that no prior type reference has synthesised yet is materialised
/// from `stdlib_meta.bin` on demand (mirror of `lower_type_ref`'s enum
/// fallback), so `FileOpenMode::WRITE` resolves from a sibling module.
/// A non-identifier namespace (`Module::Color::Red`) is not yet resolvable.
/// Pushes the relevant diagnostic and returns `None` on any miss.
fn resolve_namespace(ctx: &mut LowerCtx, namespace: &AstExpression) -> Option<TypeId> {
    let ExpressionKind::Identifier(ns_name) = &namespace.kind else {
        ctx.err(SemanticError::undefined_namespace(
            "(complex expression)",
            namespace.span,
        ));
        return None;
    };
    if let Some(id) = ctx.naming.ids.lookup_type(ns_name) {
        return Some(id);
    }
    if ctx.stdlib_meta.find_enum_any_module(ns_name).is_some() {
        if let Some(id) =
            crate::hir_builder::stdlib_class::synthesize_enum(ctx, ns_name, namespace.span)
        {
            return Some(id);
        }
    }
    ctx.err(SemanticError::undefined_namespace(ns_name, namespace.span));
    None
}

/// When `ns_id` is an enum that has **no** variant named `name`, return
/// the enum's name (so the caller can emit `unknown_enum_variant`).
/// `None` when `ns_id` is not an enum (genuine associated-constant
/// namespace) or `name` is a real variant.
fn enum_name_if_missing_variant(ctx: &LowerCtx, ns_id: TypeId, name: &str) -> Option<String> {
    ctx.program
        .types
        .iter()
        .find(|(id, _)| *id == ns_id)
        .and_then(|(_, def)| match def {
            HirTypeDef::Enum {
                name: enum_name,
                variants,
                ..
            } if !variants.iter().any(|v| v.name == name) => Some(enum_name.clone()),
            _ => None,
        })
}

/// When `ns_id` is a **payload-bearing** enum and `name` one of its
/// variants, return `(variant_index, discriminant, payload_arity,
/// enum_name)`. `None` for a payload-free enum (stays a bare-tag
/// `ScopedPath`) or a non-enum namespace.
fn payload_enum_variant(
    ctx: &LowerCtx,
    ns_id: TypeId,
    name: &str,
) -> Option<(u32, i64, usize, String)> {
    ctx.program
        .types
        .iter()
        .find(|(id, _)| *id == ns_id)
        .and_then(|(_, def)| match def {
            HirTypeDef::Enum {
                name: enum_name,
                variants,
                ..
            } if variants.iter().any(|v| !v.fields.is_empty()) => variants
                .iter()
                .enumerate()
                .find(|(_, v)| v.name == name)
                .map(|(i, v)| (i as u32, v.discriminant, v.fields.len(), enum_name.clone())),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn undefined_namespace_emits_error_node() {
        // Undefined namespace returns `HirExpr::Error` so the TypeId
        // table can't be silently referenced by an unresolved access.
        let mut ctx = LowerCtx::new();
        let ns = Expression::new(
            ExpressionKind::Identifier("Color".into()),
            sp(),
            NodeId::new(0),
        );
        let e = check(&mut ctx, &ns, "Red", sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(
            ctx.errors.len(),
            1,
            "undefined namespace must emit an error"
        );
    }

    #[test]
    fn resolves_known_namespace() {
        let mut ctx = LowerCtx::new();
        let color_id = axle_hir::TypeId::new(7);
        ctx.naming.ids.insert_type("Color".into(), color_id);
        let ns = Expression::new(
            ExpressionKind::Identifier("Color".into()),
            sp(),
            NodeId::new(0),
        );
        let e = check(&mut ctx, &ns, "Red", sp());
        let HirExprKind::ScopedPath { namespace, name } = e.kind else {
            panic!("expected ScopedPath");
        };
        assert_eq!(namespace, color_id);
        assert_eq!(name, "Red");
        assert!(ctx.errors.is_empty());
    }

    /// Register a payload-free `enum Color { Red, Green }` in the type
    /// table and the naming map; return its `TypeId`.
    fn declare_color_enum(ctx: &mut LowerCtx) -> axle_hir::TypeId {
        use axle_hir::{HirEnumVariant, HirTypeDef};
        let variant = |name: &str, disc: i64| HirEnumVariant {
            name: name.into(),
            fields: vec![],
            discriminant: disc,
            span: sp(),
        };
        let id = ctx.program.push_type(HirTypeDef::Enum {
            name: "Color".into(),
            backing: HirType::I32,
            variants: vec![variant("Red", 0), variant("Green", 1)],
            span: sp(),
        });
        ctx.naming.ids.insert_type("Color".into(), id);
        id
    }

    #[test]
    fn payload_free_enum_known_variant_lowers_to_scoped_path() {
        let mut ctx = LowerCtx::new();
        let id = declare_color_enum(&mut ctx);
        let ns = Expression::new(
            ExpressionKind::Identifier("Color".into()),
            sp(),
            NodeId::new(0),
        );
        let e = check(&mut ctx, &ns, "Red", sp());
        let HirExprKind::ScopedPath { namespace, name } = e.kind else {
            panic!("expected ScopedPath");
        };
        assert_eq!(namespace, id);
        assert_eq!(name, "Red");
        assert!(ctx.errors.is_empty());
    }

    #[test]
    fn payload_free_enum_unknown_variant_emits_error() {
        // `Color::NotAVariant` must not lower to a well-typed-but-wrong
        // bare `ScopedPath` — sema rejects it with E0001.
        let mut ctx = LowerCtx::new();
        declare_color_enum(&mut ctx);
        let ns = Expression::new(
            ExpressionKind::Identifier("Color".into()),
            sp(),
            NodeId::new(0),
        );
        let e = check(&mut ctx, &ns, "NotAVariant", sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(
            ctx.errors.len(),
            1,
            "bad enum variant must emit exactly one diagnostic"
        );
    }
}
