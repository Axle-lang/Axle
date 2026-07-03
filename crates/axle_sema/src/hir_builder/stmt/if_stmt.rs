//! `if cond { then } else { else_branch }`  /  chained `else if`.
//!
//! Straight structural conversion: walk the condition, the
//! then-block, the optional else-block, and (if present) recurse
//! into the chained `else if` statement.

use super::{block, convert_statement};
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;
use axle_ast::statement::Block as AstBlock;
use axle_ast::{Expression as AstExpression, Statement as AstStatement};
use axle_diagnostics::Span;
use axle_hir::{HirIfStmt, HirStmt, HirStmtKind};

pub(crate) fn check(
    ctx: &mut LowerCtx,
    condition: &AstExpression,
    then_block: &AstBlock,
    else_block: Option<&AstBlock>,
    else_if: Option<&AstStatement>,
    span: Span,
) -> HirStmt {
    let cond = expr::convert_expression(ctx, condition);
    // Propagate the condition into fresh bounds + null-narrowing
    // frames so the then-block can prove `arr[i]` accesses against
    // the tightened range AND can dereference `x` proven non-null.
    // The else side gets its own frames with the *negated* condition
    // propagated, so a tail like `else if (i < 20) { … }` sees `i
    // >= 10` from the outer `if (i < 10)`, and an else after `if
    // (x == null)` sees `x` non-null.
    let then_hir = ctx.with_narrowed_guard(&cond, false, |ctx| block::convert(ctx, then_block));
    // Else / else-if branch — opens sibling frames with the
    // negation in scope, then lowers the block / chained statement
    // inside it. Closing the frames after both leaves the parent
    // scope untouched.
    let (else_hir, else_if_hir) = if else_block.is_some() || else_if.is_some() {
        ctx.with_narrowed_guard(&cond, true, |ctx| {
            let eb = else_block.map(|b| block::convert(ctx, b));
            let ei = else_if.map(|s| Box::new(convert_statement(ctx, s)));
            (eb, ei)
        })
    } else {
        (None, None)
    };
    // A terminal `else` block and an `else if` chain are mutually
    // exclusive in the source grammar; fold them into the single
    // `else_arm` sum (block wins if both were somehow present).
    let else_arm = else_hir
        .map(axle_hir::HirElse::Block)
        .or_else(|| else_if_hir.map(axle_hir::HirElse::ElseIf));
    HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: cond,
            then_block: then_hir,
            else_arm,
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
        assert!(i.else_block().is_none());
        assert!(i.else_if().is_none());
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
        assert!(i.else_block().is_some());
    }
}
