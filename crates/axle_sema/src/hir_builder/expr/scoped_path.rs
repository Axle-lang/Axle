//! `Namespace::name` — enum variant or associated constant access.
//!
//! The AST stores the namespace as a free-form `Expression`; HIR
//! requires a `TypeId` because codegen needs a static table lookup.
//! Real resolution — walking `namespace` to find the declared
//! class/struct/enum — lands when the `HirProgram.types` table is
//! populated (P.8). Until then we emit a placeholder `TypeId(0)` and
//! keep the variant name verbatim, so the shape of the HIR is
//! correct even if the target id isn't.

use super::super::ctx::SemaCtx;
use crate::error::SemanticError;
use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirType, TypeId};

pub fn check(
    ctx: &mut SemaCtx,
    namespace: &AstExpression,
    name: &str,
    span: Span,
) -> HirExpr {
    // Typical shape is `Color::Red` — a bare `Identifier` holding
    // the enum / class name. We look that up in the type table;
    // anything more structured (`Module::Color::Red`) is not yet
    // resolvable and emits an error.
    //
    // Audit v5 Phase P: on miss we now return `HirExpr::Error`
    // instead of synthesising a `ScopedPath` pointing at
    // `TypeId::new(0)` — the sentinel used to silently reference
    // whichever user type occupied slot 0.
    let ns_id = match &namespace.kind {
        ExpressionKind::Identifier(ns_name) => {
            let Some(id) = ctx.naming.types_by_name.get(ns_name).copied() else {
                ctx.err(SemanticError::undefined_namespace(ns_name, namespace.span));
                return ctx.make_error(span, HirType::Unit);
            };
            id
        }
        _ => {
            ctx.err(SemanticError::undefined_namespace(
                "(complex expression)",
                namespace.span,
            ));
            return ctx.make_error(span, HirType::Unit);
        }
    };
    ctx.make_expr(span, HirType::User(ns_id), HirExprKind::ScopedPath {
        namespace: ns_id,
        name: name.to_string(),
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
        // Audit v5 Phase P: undefined namespace used to emit a
        // `ScopedPath { namespace: TypeId(0) }` sentinel. It now
        // returns `HirExpr::Error` so the TypeId table can't be
        // silently referenced by an unresolved access.
        let mut ctx = SemaCtx::new();
        let ns = Expression::new(
            ExpressionKind::Identifier("Color".into()),
            sp(),
            NodeId::new(0),
        );
        let e = check(&mut ctx, &ns, "Red", sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1, "undefined namespace must emit an error");
    }

    #[test]
    fn resolves_known_namespace() {
        let mut ctx = SemaCtx::new();
        let color_id = axle_hir::TypeId::new(7);
        ctx.naming.types_by_name.insert("Color".into(), color_id);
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
}
