//! `Namespace::name` — enum variant or associated constant access.
//!
//! The AST stores the namespace as a free-form `Expression`; HIR
//! requires a `TypeId` so codegen can do a static table lookup.
//! Only bare-identifier namespaces are resolvable — richer paths
//! emit a diagnostic.

use axle_common::target::{axis, Arch, Platform};
use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_ast::expression::{Expression as AstExpression, ExpressionKind};
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirTypeDef;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::primitive_members;
use crate::hir_builder::stdlib_class;

/// The reserved namespace a target axis is read through.
const TARGET_NAMESPACE: &str = "target";

/// The stdlib enums the two axes lower to (`std/sys/target`).
const TARGET_OS_ENUM: &str = "TargetOs";
const TARGET_ARCH_ENUM: &str = "TargetArch";

pub(crate) fn check(
    ctx: &mut LowerCtx,
    namespace: &AstExpression,
    name: &str,
    span: Span,
) -> HirExpr {
    // `u8::MAX`: the head is a type, so the member is read off the type.
    if let ExpressionKind::PrimitiveType(primitive) = &namespace.kind {
        return primitive_members::bound(ctx, *primitive, name, span);
    }
    // The namespace and the name to build from. `target::os` answers with
    // a stdlib enum and a variant; everything else is the typical shape
    // `Color::Red` — a bare `Identifier` holding the enum / class name,
    // resolved (or synthesised) by `resolve_namespace`.
    let resolved = match target_axis(ctx, namespace, name, span) {
        TargetAxis::NotTarget => resolve_namespace(ctx, namespace).map(|id| (id, name)),
        TargetAxis::Value { enum_id, variant } => Some((enum_id, variant)),
        TargetAxis::Refused => None,
    };
    // On miss we return `HirExpr::Error` rather than a sentinel `TypeId(0)`.
    let Some((ns_id, name)) = resolved else {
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
    // `Class::FIELD` — a `static` class field, registered as a global keyed by
    // the qualified name, so the read is the `Global` node a top-level `const`
    // produces. Asked before the enum-variant check: the namespaces are disjoint,
    // so the miss below would report a variant that never existed.
    let key = naming::static_field_of(&ctx.pretty_type(&HirType::User(ns_id)), name);
    if let Some((gid, ty)) = ctx.naming.ids.lookup_global(&key) {
        let ty = ty.clone();
        return ctx.make_expr(span, ty, HirExprKind::Global(gid));
    }
    // A payload-free enum's variant lowers to a bare-tag `ScopedPath`: when
    // `ns_id` is an enum, `name` must be a real variant, or a typo like
    // `Color::NotAVariant` reaches codegen as well-typed-but-wrong HIR. The bare
    // `ScopedPath` is reserved for genuine non-enum namespaces.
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

/// What the namespace `target` resolved to.
enum TargetAxis {
    /// Not `target::…` — an ordinary path.
    NotTarget,
    /// The stdlib enum and the variant this build's facts name.
    Value {
        enum_id: TypeId,
        variant: &'static str,
    },
    /// `target::…` naming no axis, or an enum that could not be found;
    /// the diagnostic is already filed.
    Refused,
}

/// The reserved namespace `target` — the build's own axes, as values.
///
/// `target::os` and `target::arch` answer with a variant of `TargetOs` /
/// `TargetArch`, so a `match` over one is an ordinary match over a
/// payload-free enum: exhaustive with no `_` arm, and a spelling no
/// target has is an unknown-variant error rather than an arm quietly
/// never taken.
///
/// It is asked before the type table so a program cannot shadow the
/// namespace: what these answer is what `@target(…)` filtered the
/// declarations with, and one build with two readings of its own target
/// is the failure the whole mechanism exists to prevent.
fn target_axis(
    ctx: &mut LowerCtx,
    namespace: &AstExpression,
    name: &str,
    span: Span,
) -> TargetAxis {
    let ExpressionKind::Identifier(ns_name) = &namespace.kind else {
        return TargetAxis::NotTarget;
    };
    if ns_name != TARGET_NAMESPACE {
        return TargetAxis::NotTarget;
    }
    let (enum_name, variant) = match name {
        axis::OS => (
            TARGET_OS_ENUM,
            platform_variant(ctx.opts.target_facts.target.os),
        ),
        axis::ARCH => (
            TARGET_ARCH_ENUM,
            arch_variant(ctx.opts.target_facts.target.arch),
        ),
        // A closed set, like the axes a `when` may name: an unknown one
        // would be a value that is silently nothing rather than a typo
        // somebody is told about.
        _ => {
            ctx.err(SemanticError::target_axis_unknown(
                name,
                axis::READABLE,
                span,
            ));
            return TargetAxis::Refused;
        }
    };
    match axis_enum(ctx, enum_name, span) {
        Some(enum_id) => TargetAxis::Value { enum_id, variant },
        None => TargetAxis::Refused,
    }
}

/// The enum a target axis reads as, from the type table or materialised
/// out of the stdlib metadata the way any cross-module enum is.
fn axis_enum(ctx: &mut LowerCtx, enum_name: &str, span: Span) -> Option<TypeId> {
    if let Some(id) = ctx.naming.ids.lookup_type(enum_name) {
        return Some(id);
    }
    if ctx.stdlib_meta.find_enum_any_module(enum_name).is_some() {
        return stdlib_class::synthesize_enum(ctx, enum_name, span);
    }
    // Only reachable with no stdlib metadata at all — a bare-bones test
    // harness. Reported rather than silently typed as something else.
    ctx.err(SemanticError::undefined_namespace(enum_name, span));
    None
}

/// `TargetOs`'s variant for a platform. Exhaustive on purpose: a fourth
/// platform must not compile until it has a name here.
fn platform_variant(platform: Platform) -> &'static str {
    use axle_common::target::Platform;
    match platform {
        Platform::Windows => "WINDOWS",
        Platform::MacOs => "MACOS",
        Platform::Linux => "LINUX",
    }
}

/// `TargetArch`'s variant, for the same reason.
fn arch_variant(arch: Arch) -> &'static str {
    use axle_common::target::Arch;
    match arch {
        Arch::X86_64 => "X86_64",
        Arch::Aarch64 => "AARCH64",
    }
}

/// Resolve the namespace of a `Namespace::name` path to its `TypeId`.
///
/// A bare identifier is looked up in the type table; a cross-module stdlib
/// enum that no earlier type reference synthesised is materialised
/// from `stdlib_meta.bin` on demand (mirror of `lower_type_ref`'s enum
/// fallback), so `FileOpenMode::WRITE` resolves from a sibling module.
/// A non-identifier namespace (`Module::Color::Red`) is not resolvable.
/// Pushes the relevant diagnostic and returns `None` on any miss.
fn resolve_namespace(ctx: &mut LowerCtx, namespace: &AstExpression) -> Option<TypeId> {
    let ExpressionKind::Identifier(ns_name) = &namespace.kind else {
        // A module-qualified path (`Module::Color::Red`) parses with a
        // `ScopedPath` namespace. Name the real cause instead of the opaque
        // "(complex expression)" so the user isn't misled toward an
        // undefined-namespace fix.
        if let Some(path) = render_scoped_path(namespace) {
            ctx.err(SemanticError::qualified_path_unsupported(
                &path,
                namespace.span,
            ));
        } else {
            ctx.err(SemanticError::undefined_namespace(
                "(complex expression)",
                namespace.span,
            ));
        }
        return None;
    };
    if let Some(id) = ctx.naming.ids.lookup_type(ns_name) {
        return Some(id);
    }
    if ctx.stdlib_meta.find_enum_any_module(ns_name).is_some() {
        // Two stdlib modules declaring an enum of the same name make a bare
        // `Name::Variant` ambiguous — `find_enum_any_module` resolves it
        // first-wins, silently grafting one enum's discriminants. Reject rather
        // than miscompile; stdlib enum names are unique, so this is latent.
        if ctx.stdlib_meta.enum_module_count(ns_name) > 1 {
            ctx.err(SemanticError::ambiguous_stdlib_enum(
                ns_name,
                namespace.span,
            ));
            return None;
        }
        if let Some(id) = stdlib_class::synthesize_enum(ctx, ns_name, namespace.span) {
            return Some(id);
        }
    }
    ctx.err(SemanticError::undefined_namespace(ns_name, namespace.span));
    None
}

/// Render a scoped-path expression back to `A::B::C` source form for a
/// diagnostic, or `None` for any other shape. Only `Identifier` and
/// `ScopedPath` are module-qualifier segments; anything else (a call,
/// index, …) is a genuinely complex expression the caller reports
/// separately.
fn render_scoped_path(expr: &AstExpression) -> Option<String> {
    match &expr.kind {
        ExpressionKind::Identifier(name) => Some(name.clone()),
        ExpressionKind::ScopedPath {
            namespace, name, ..
        } => Some(format!("{}::{}", render_scoped_path(namespace)?, name)),
        _ => None,
    }
}

/// When `ns_id` is an enum that has **no** variant named `name`, return
/// the enum's name (so the caller can emit `unknown_enum_variant`).
/// `None` when `ns_id` is not an enum (genuine associated-constant
/// namespace) or `name` is a real variant.
///
/// The variant list is a *contents* question, so it is asked of
/// [`axle_hir::program::HirProgram::resolved_def`]: a declaration lowered before the
/// enum it names — `Button::Right` in a method body above `enum Button` —
/// still holds pass 1's reservation, whose variant list is empty. Reading it
/// directly would report every variant of a forward-declared enum missing.
/// The `None` routes the caller to the bare-tag `ScopedPath`, which the enum's
/// own lowering later completes.
fn enum_name_if_missing_variant(ctx: &LowerCtx, ns_id: TypeId, name: &str) -> Option<String> {
    ctx.program.resolved_def(ns_id).and_then(|def| match def {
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
    // A *contents* question — see `enum_name_if_missing_variant` for why a
    // reservation must not answer it.
    ctx.program.resolved_def(ns_id).and_then(|def| match def {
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
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    use super::*;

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
        let color_id = TypeId::new(7);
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
    fn declare_color_enum(ctx: &mut LowerCtx) -> axle_hir_core::ids::TypeId {
        use axle_hir::program::{HirEnumVariant, HirTypeDef};
        let variant = |name: &str, disc: i64| HirEnumVariant {
            name: name.into(),
            fields: vec![],
            discriminant: disc,
            span: sp(),
        };
        let id = ctx.program.push_type(HirTypeDef::Enum {
            name: "Color".into(),
            backing: HirType::I32,
            implements: Vec::new(),
            methods: Vec::new(),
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

    /// Register a payload-bearing `enum Shape { Dot, Box(i32) }` — the
    /// presence of a payload variant forces even the nullary `Dot` to
    /// lower via `EnumCtor` (its value is the `{ tag, storage }` union).
    fn declare_shape_enum(ctx: &mut LowerCtx) -> axle_hir_core::ids::TypeId {
        use axle_hir::program::{HirEnumVariant, HirTypeDef};
        let id = ctx.program.push_type(HirTypeDef::Enum {
            name: "Shape".into(),
            backing: HirType::I32,
            implements: Vec::new(),
            methods: Vec::new(),
            variants: vec![
                HirEnumVariant {
                    name: "Dot".into(),
                    fields: vec![],
                    discriminant: 0,
                    span: sp(),
                },
                HirEnumVariant {
                    name: "Box".into(),
                    fields: vec![HirType::I32],
                    discriminant: 1,
                    span: sp(),
                },
            ],
            span: sp(),
        });
        ctx.naming.ids.insert_type("Shape".into(), id);
        id
    }

    /// A nullary variant of a payload-bearing enum lowers to an
    /// `EnumCtor` with an empty payload — codegen still builds the
    /// `{ tag, storage }` struct.
    #[test]
    fn test_scoped_path_nullary_variant_of_payload_enum_is_enum_ctor() {
        let mut ctx = LowerCtx::new();
        let id = declare_shape_enum(&mut ctx);
        let ns = Expression::new(
            ExpressionKind::Identifier("Shape".into()),
            sp(),
            NodeId::new(0),
        );
        let e = check(&mut ctx, &ns, "Dot", sp());
        let HirExprKind::EnumCtor {
            enum_ty, payload, ..
        } = e.kind
        else {
            panic!("expected EnumCtor for a payload-bearing enum's nullary variant");
        };
        assert_eq!(enum_ty, id);
        assert!(payload.is_empty());
        assert!(ctx.errors.is_empty());
    }

    /// A payload-bearing variant referenced as a bare value (no
    /// arguments) needs its payload — emit `enum_ctor_arity` exactly
    /// once and recover with an error node.
    #[test]
    fn test_scoped_path_payload_variant_without_args_emits_arity_error() {
        let mut ctx = LowerCtx::new();
        declare_shape_enum(&mut ctx);
        let ns = Expression::new(
            ExpressionKind::Identifier("Shape".into()),
            sp(),
            NodeId::new(0),
        );
        let e = check(&mut ctx, &ns, "Box", sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(
            ctx.errors.len(),
            1,
            "payload variant referenced without args must emit exactly one diagnostic"
        );
    }

    /// Pins the `id == index` lookup contract directly: for a `ns_id`
    /// that is an enum in the type table, the O(1) `.get(ns_id.0)` in
    /// both helpers must observe the same definition a linear
    /// `.find(|(id, _)| *id == ns_id)` scan would — `Red` resolves as a
    /// known variant (no diagnostic), `Magenta` is rejected. Equivalent
    /// to the pre-fix scan because the table satisfies `id == index`.
    #[test]
    fn test_scoped_path_indexed_lookup_matches_scan_for_known_and_missing_variant() {
        let mut ctx = LowerCtx::new();
        let id = declare_color_enum(&mut ctx);
        // Sanity: the table honours `id == index`, so `.get(id.0)`
        // resolves the very entry a `.find(id == ns_id)` scan would.
        assert_eq!(ctx.program.types[id.0 as usize].0, id);

        let ns = || {
            Expression::new(
                ExpressionKind::Identifier("Color".into()),
                sp(),
                NodeId::new(0),
            )
        };

        let known = check(&mut ctx, &ns(), "Red", sp());
        assert!(matches!(known.kind, HirExprKind::ScopedPath { .. }));
        assert!(ctx.errors.is_empty(), "known variant must not diagnose");

        let missing = check(&mut ctx, &ns(), "Magenta", sp());
        assert!(matches!(missing.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1, "missing variant must diagnose once");
    }

    /// Pins the not-found path of the `.get` swap: a `ns_id` past the
    /// end of `types` (an out-of-range id) must degrade to `None` in
    /// both helpers — exactly as the previous `.find` miss did — so
    /// neither `payload_enum_variant` nor `enum_name_if_missing_variant`
    /// fires, and the access falls through to a bare `ScopedPath`
    /// (associated-constant namespace). Guards against `.get` ever being
    /// replaced by a panicking direct index.
    #[test]
    fn test_scoped_path_out_of_range_namespace_id_degrades_to_scoped_path() {
        let mut ctx = LowerCtx::new();
        // `types` is empty, so any positive id is out of range. The
        // naming table still resolves the namespace to that id.
        let dangling = TypeId::new(9);
        assert!(ctx.program.types.get(dangling.0 as usize).is_none());
        ctx.naming.ids.insert_type("Color".into(), dangling);

        let ns = Expression::new(
            ExpressionKind::Identifier("Color".into()),
            sp(),
            NodeId::new(0),
        );
        let e = check(&mut ctx, &ns, "Red", sp());
        let HirExprKind::ScopedPath { namespace, name } = e.kind else {
            panic!("out-of-range namespace id must fall through to ScopedPath, not panic");
        };
        assert_eq!(namespace, dangling);
        assert_eq!(name, "Red");
        assert!(ctx.errors.is_empty());
    }
}
