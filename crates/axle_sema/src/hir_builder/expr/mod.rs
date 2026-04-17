//! AST expression → HIR expression conversion dispatcher.
//!
//! Per audit §5.1, every `ExpressionKind` variant routes to a
//! dedicated thematic module. Themes are added one at a time; any
//! variant not yet implemented falls through to
//! [`error_placeholder`] which produces a `HirExpr::Error` so the
//! rest of the tree can still be walked.

use super::ctx::SemaCtx;
use axle_ast::Expression as AstExpression;
use axle_hir::{HirExpr, HirType};

/// Convert an AST expression to its HIR counterpart.
///
/// The dispatcher is intentionally kept thin — each `ExpressionKind`
/// variant delegates to a thematic module under [`super::expr`]. If a
/// variant is not yet covered, we emit a `HirExpr::Error` placeholder
/// rather than panicking so that in-flight conversion work doesn't
/// abort the whole build.
pub fn convert_expression(ctx: &mut SemaCtx, expr: &AstExpression) -> HirExpr {
    // Catch-all for variants whose theme module has not yet landed.
    // Deliberate wildcard while the conversion is being built theme
    // by theme; removed as each variant becomes implemented.
    let _ = &expr.kind;
    error_placeholder(ctx, expr)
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
    use axle_ast::{Expression, ExpressionKind, NodeId};
    use axle_common::Span;
    use axle_hir::HirExprKind;

    #[test]
    fn unhandled_expression_yields_error_placeholder() {
        let mut ctx = SemaCtx::new();
        let e = Expression::new(
            ExpressionKind::IntLiteral(42),
            Span::new(0, 2),
            NodeId::new(0),
        );
        let hir = convert_expression(&mut ctx, &e);
        assert!(matches!(hir.kind, HirExprKind::Error));
        assert_eq!(hir.ty, HirType::Unit);
    }
}
