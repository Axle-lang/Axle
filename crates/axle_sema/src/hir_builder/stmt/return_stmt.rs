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
    let hir = value.map(|e| expr::convert_expression(ctx, e));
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
}
