//! `if cond { then } else { else_branch }` / chained `else if` — structural
//! conversion; the condition's proof is propagated into both branch frames by
//! the `with_narrowed_guard` calls below.

use axle_diagnostics::Span;

use axle_ast::expression::Expression as AstExpression;
use axle_ast::statement::Block as AstBlock;
use axle_ast::statement::Statement as AstStatement;
use axle_hir::stmt::{HirElse, HirIfStmt, HirStmt, HirStmtKind};

use super::{block, convert_statement};
use crate::hir_builder::ctx::{Guard, LowerCtx};
use crate::hir_builder::expr;

pub(crate) fn check(
    ctx: &mut LowerCtx,
    condition: &AstExpression,
    then_block: &AstBlock,
    else_block: Option<&AstBlock>,
    else_if: Option<&AstStatement>,
    span: Span,
) -> HirStmt {
    let cond = expr::convert_expression(ctx, condition);
    // Propagate the condition into fresh bounds + null-narrowing frames so the
    // then-block proves `arr[i]` (tightened range) and dereferences `x` proven
    // non-null; the else side gets the *negated* condition.
    let then_hir = ctx.with_narrowed_guard(&cond, Guard::Holds, |ctx| {
        block::convert_as_statement(ctx, then_block)
    });
    // Else / else-if branch — opens sibling frames with the
    // negation in scope, then lowers the block / chained statement
    // inside it. Closing the frames after both leaves the parent
    // scope untouched.
    let (else_hir, else_if_hir) = if else_block.is_some() || else_if.is_some() {
        ctx.with_narrowed_guard(&cond, Guard::Fails, |ctx| {
            let eb = else_block.map(|b| block::convert_as_statement(ctx, b));
            let ei = else_if.map(|s| Box::new(convert_statement(ctx, s)));
            (eb, ei)
        })
    } else {
        (None, None)
    };
    // Guard-clause narrowing: `if (bad) { return/throw/break/continue }` with no else narrows
    // the following statements with the **negated** condition, so `arr[i]` after an early
    // return is in bounds. Restricted to the no-else shape; invalidated by any reassignment.
    if else_block.is_none() && else_if.is_none() && then_hir.leaves_join() {
        use crate::hir_builder::bounds::propagate;
        use crate::hir_builder::{null_propagate, type_propagate};

        propagate::propagate_from_negated_condition(&cond, &mut ctx.fn_ctx.bounds_scope);
        null_propagate::propagate_from_negated_condition(&cond, &mut ctx.fn_ctx.null_scope);
        type_propagate::propagate_from_negated_condition(&cond, &mut ctx.fn_ctx.type_scope);
    }
    // A terminal `else` block and an `else if` chain are mutually
    // exclusive in the source grammar; fold them into the single
    // `else_arm` sum (block wins if both were somehow present).
    let else_arm = else_hir
        .map(HirElse::Block)
        .or_else(|| else_if_hir.map(HirElse::ElseIf));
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
    use axle_common::NodeId;

    use axle_ast::expression::{Expression, ExpressionKind};

    use super::*;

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
