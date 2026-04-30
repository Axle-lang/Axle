//! `if cond { then } else { else_branch }`  /  chained `else if`.
//!
//! Straight structural conversion: walk the condition, the
//! then-block, the optional else-block, and (if present) recurse
//! into the chained `else if` statement.

use super::super::ctx::LowerCtx;
use super::super::expr;
use super::{block, convert_statement};
use axle_ast::statement::Block as AstBlock;
use axle_ast::{Expression as AstExpression, Statement as AstStatement};
use axle_diagnostics::Span;
use axle_hir::{HirIfStmt, HirStmt, HirStmtKind};

pub fn check(
    ctx: &mut LowerCtx,
    condition: &AstExpression,
    then_block: &AstBlock,
    else_block: Option<&AstBlock>,
    else_if: Option<&AstStatement>,
    span: Span,
) -> HirStmt {
    let cond = expr::convert_expression(ctx, condition);
    // Propagate the condition into a fresh bounds frame so the
    // then-block can prove `arr[i]` accesses against the tightened
    // range (audit `axle_bounds_check_audit.md` cas 4). Negation /
    // else-branch propagation is intentionally out of scope.
    ctx.bounds_scope.push();
    super::super::bounds::propagate::propagate_from_condition(&cond, &mut ctx.bounds_scope);
    let then_hir = block::convert(ctx, then_block);
    ctx.bounds_scope.pop();
    let else_hir = else_block.map(|b| block::convert(ctx, b));
    let else_if_hir = else_if.map(|s| Box::new(convert_statement(ctx, s)));
    HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: cond,
            then_block: then_hir,
            else_block: else_hir,
            else_if: else_if_hir,
        }),
        span,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_common::NodeId;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn if_then_without_else() {
        let mut ctx = LowerCtx::new();
        let cond = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let then_b = AstBlock::empty(sp());
        let stmt = check(&mut ctx, &cond, &then_b, None, None, sp());
        let HirStmtKind::If(i) = stmt.kind else {
            panic!();
        };
        assert!(i.else_block.is_none());
        assert!(i.else_if.is_none());
    }

    #[test]
    fn if_with_else_block() {
        let mut ctx = LowerCtx::new();
        let cond = Expression::new(ExpressionKind::BoolLiteral(false), sp(), NodeId::new(0));
        let then_b = AstBlock::empty(sp());
        let else_b = AstBlock::empty(sp());
        let stmt = check(&mut ctx, &cond, &then_b, Some(&else_b), None, sp());
        let HirStmtKind::If(i) = stmt.kind else {
            panic!();
        };
        assert!(i.else_block.is_some());
    }
}
