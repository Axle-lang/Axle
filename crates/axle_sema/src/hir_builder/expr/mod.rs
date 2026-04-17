//! AST expression → HIR expression conversion dispatcher.
//!
//! Per audit §5.1, every `ExpressionKind` variant routes to a
//! dedicated thematic module. Themes are added one at a time; any
//! variant not yet implemented falls through to
//! [`error_placeholder`] which produces a `HirExpr::Error` so the
//! rest of the tree can still be walked.

pub mod literals;
pub mod unary;

use super::ctx::SemaCtx;
use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_hir::{HirExpr, HirType};

/// Convert an AST expression to its HIR counterpart.
///
/// Each `ExpressionKind` variant delegates to a thematic module.
/// Variants not yet covered fall through to [`error_placeholder`].
pub fn convert_expression(ctx: &mut SemaCtx, expr: &AstExpression) -> HirExpr {
    match &expr.kind {
        ExpressionKind::IntLiteral(v) => literals::int_literal(ctx, *v, expr.span),
        ExpressionKind::FloatLiteral(v) => literals::float_literal(ctx, *v, expr.span),
        ExpressionKind::BoolLiteral(b) => literals::bool_literal(ctx, *b, expr.span),
        ExpressionKind::CharLiteral(c) => literals::char_literal(ctx, *c, expr.span),
        ExpressionKind::StringLiteral(s) => literals::string_literal(ctx, s, expr.span),
        ExpressionKind::NullLiteral => literals::null_literal(ctx, expr.span),

        ExpressionKind::Unary { op, operand } => unary::check(ctx, op, operand, expr.span),

        // Variants not yet converted fall through to an Error
        // placeholder. Each subsequent commit replaces one of these
        // with a real call into a thematic module.
        _ => error_placeholder(ctx, expr),
    }
}

/// Emit a `HirExpr::Error` placeholder for a not-yet-converted
/// expression variant. Sema doesn't push a diagnostic here — the
/// caller is expected to have reported the failure if it is one.
pub(super) fn error_placeholder(ctx: &mut SemaCtx, expr: &AstExpression) -> HirExpr {
    HirExpr::error(ctx.alloc_hir_node_id(), expr.span, HirType::Unit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, NodeId};
    use axle_common::Span;
    use axle_hir::HirExprKind;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn ast_expr(kind: ExpressionKind) -> Expression {
        Expression::new(kind, sp(), NodeId::new(0))
    }

    #[test]
    fn int_literal_routes_to_literals_module() {
        let mut ctx = SemaCtx::new();
        let hir = convert_expression(&mut ctx, &ast_expr(ExpressionKind::IntLiteral(7)));
        assert!(matches!(hir.kind, HirExprKind::IntLiteral(7)));
        assert_eq!(hir.ty, HirType::I32);
    }

    #[test]
    fn bool_literal_routes_to_literals_module() {
        let mut ctx = SemaCtx::new();
        let hir = convert_expression(&mut ctx, &ast_expr(ExpressionKind::BoolLiteral(true)));
        assert!(matches!(hir.kind, HirExprKind::BoolLiteral(true)));
        assert_eq!(hir.ty, HirType::Bool);
    }

    #[test]
    fn string_literal_routes_to_literals_module() {
        let mut ctx = SemaCtx::new();
        let hir = convert_expression(
            &mut ctx,
            &ast_expr(ExpressionKind::StringLiteral("hi".into())),
        );
        assert_eq!(hir.ty, HirType::String);
        assert!(matches!(hir.kind, HirExprKind::StringLiteral(_)));
    }

    #[test]
    fn unhandled_variant_falls_through_to_error() {
        let mut ctx = SemaCtx::new();
        // Identifier isn't converted yet — expect Error placeholder.
        let hir = convert_expression(
            &mut ctx,
            &ast_expr(ExpressionKind::Identifier("x".into())),
        );
        assert!(matches!(hir.kind, HirExprKind::Error));
    }
}
