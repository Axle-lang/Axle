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
use axle_ast::Expression as AstExpression;
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirType, TypeId};

pub fn check(
    ctx: &mut SemaCtx,
    _namespace: &AstExpression,
    name: &str,
    span: Span,
) -> HirExpr {
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::Unit,
        HirExprKind::ScopedPath {
            namespace: TypeId::new(0),
            name: name.to_string(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn keeps_name_and_uses_placeholder_type_id() {
        let mut ctx = SemaCtx::new();
        let ns = Expression::new(
            ExpressionKind::Identifier("Color".into()),
            sp(),
            NodeId::new(0),
        );
        let e = check(&mut ctx, &ns, "Red", sp());
        let HirExprKind::ScopedPath { namespace, name } = e.kind else {
            panic!("expected ScopedPath");
        };
        assert_eq!(namespace.0, 0);
        assert_eq!(name, "Red");
    }
}
