//! `defer <stmt>` — the deferred statement is lowered where it is written, and
//! `drop_insertion` splices it into the HIR at every exit of the scope, so the
//! lowering here decides nothing but the boxed inner statement.

use axle_diagnostics::Span;

use axle_ast::statement::Statement as AstStatement;
use axle_hir::stmt::{HirStmt, HirStmtKind};

use super::convert_statement;
use crate::hir_builder::ctx::LowerCtx;

pub(crate) fn defer(ctx: &mut LowerCtx, inner: &AstStatement, span: Span) -> HirStmt {
    let inner_hir = Box::new(convert_statement(ctx, inner));
    HirStmt::new(HirStmtKind::Defer(inner_hir), span)
}

#[cfg(test)]
mod tests {
    use axle_common::NodeId;

    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::statement::{Block as AstBlock, StatementKind};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A `defer` of a block lowers to a deferred block: the block is the body the
    /// scope exit replays, so it must stay a block and not be flattened into the
    /// enclosing statement list.
    #[test]
    fn test_defer_of_a_block_keeps_the_block_as_its_body() {
        let mut ctx = LowerCtx::new();
        let inner = AstStatement::new(
            StatementKind::Block(Box::new(AstBlock::empty(sp()))),
            sp(),
            NodeId::new(0),
        );
        let deferred = defer(&mut ctx, &inner, sp());
        let HirStmtKind::Defer(body) = deferred.kind else {
            panic!("a defer must lower to a Defer statement");
        };
        assert!(matches!(body.kind, HirStmtKind::Block(_)));
    }

    /// A `defer` of an expression statement keeps the expression statement as its
    /// body, so the release replays exactly the call that was deferred.
    #[test]
    fn test_defer_of_an_expression_statement_keeps_the_expression_as_its_body() {
        let mut ctx = LowerCtx::new();
        let call = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let inner = AstStatement::new(StatementKind::Expression(call), sp(), NodeId::new(0));
        let deferred = defer(&mut ctx, &inner, sp());
        let HirStmtKind::Defer(body) = deferred.kind else {
            panic!("a defer must lower to a Defer statement");
        };
        assert!(matches!(body.kind, HirStmtKind::Expression(_)));
    }
}
