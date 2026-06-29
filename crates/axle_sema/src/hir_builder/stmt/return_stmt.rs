//! `return;` / `return expr;`
//!
//! Trivial: the AST already carries an `Option<Expression>`. If
//! present, convert it; otherwise emit a bare `HirStmtKind::Return(None)`.
//! Return-type compatibility against the enclosing function
//! signature is checked in a later pass (the caller does not yet
//! track enclosing-function state).

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirStmt, HirStmtKind};

pub(crate) fn check(ctx: &mut LowerCtx, value: Option<&AstExpression>, span: Span) -> HirStmt {
    let mut hir = value.map(|e| expr::convert_expression(ctx, e));
    // Primitive→trait coercion (§5.11.5): a primitive `return` value flowing
    // into a trait-typed return slot is boxed so it carries the `__type_id`
    // RTTI header trait dispatch needs. The declared return type is pinned by
    // `HirFunctionBuilder::build`; the late return-type check is box-aware.
    if let (Some(ret_expr), Some(ret_ty)) = (hir.as_mut(), ctx.fn_ctx.current_return_type.clone()) {
        crate::hir_builder::expr::dispatch::calls::try_box_coercion(ctx, ret_expr, &ret_ty);
    }
    HirStmt::new(HirStmtKind::Return(hir), span)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_common::NodeId;
    use axle_hir::HirExprKind;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn return_with_value() {
        let mut ctx = LowerCtx::new();
        let v = Expression::new(ExpressionKind::IntLiteral(3), sp(), NodeId::new(0));
        let stmt = check(&mut ctx, Some(&v), sp());
        let HirStmtKind::Return(Some(e)) = stmt.kind else {
            panic!();
        };
        assert!(matches!(e.kind, HirExprKind::IntLiteral(3)));
    }

    #[test]
    fn bare_return() {
        let mut ctx = LowerCtx::new();
        let stmt = check(&mut ctx, None, sp());
        assert!(matches!(stmt.kind, HirStmtKind::Return(None)));
    }

    /// An operand that fails to lower (here, an undefined identifier)
    /// produces a `HirExpr::Error` sub-expression. `return` must still
    /// wrap it as `Return(Some(_))` without panicking, so the one
    /// compile surfaces the underlying diagnostic rather than aborting.
    #[test]
    fn return_of_error_expr_yields_return_some_without_panic() {
        let mut ctx = LowerCtx::new();
        let undefined = Expression::new(
            ExpressionKind::Identifier("nope".into()),
            sp(),
            NodeId::new(0),
        );
        let stmt = check(&mut ctx, Some(&undefined), sp());
        let HirStmtKind::Return(Some(e)) = stmt.kind else {
            panic!("expected Return(Some(_)) even for an error operand");
        };
        assert!(matches!(e.kind, HirExprKind::Error));
        assert!(
            !ctx.errors.is_empty(),
            "an undefined identifier must record a diagnostic"
        );
    }
}
