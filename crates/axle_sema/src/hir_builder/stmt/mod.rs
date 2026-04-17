//! AST statement → HIR statement conversion dispatcher.
//!
//! Per audit §5.1, every `StatementKind` variant routes to a
//! dedicated thematic module. Variants not yet implemented fall
//! through to [`error_placeholder`] which produces an
//! `HirStmtKind::Expression(HirExpr::Error)` so the surrounding
//! block can still be walked.

pub mod block;
pub mod if_stmt;
pub mod loops;
pub mod return_stmt;
pub mod switch;
pub mod var_decl;

use super::ctx::SemaCtx;
use super::expr;
use axle_ast::{Statement as AstStatement, StatementKind};
use axle_hir::{HirExpr, HirStmt, HirStmtKind, HirType};

/// Convert an AST statement to its HIR counterpart.
pub fn convert_statement(ctx: &mut SemaCtx, stmt: &AstStatement) -> HirStmt {
    match &stmt.kind {
        StatementKind::VariableDecl(decl) => var_decl::check(ctx, decl, stmt.span),

        StatementKind::Expression(e) => {
            let hir = expr::convert_expression(ctx, e);
            HirStmt::new(HirStmtKind::Expression(hir), stmt.span)
        }

        StatementKind::Return(opt) => return_stmt::check(ctx, opt.as_ref(), stmt.span),

        StatementKind::Break => HirStmt::new(HirStmtKind::Break, stmt.span),
        StatementKind::Continue => HirStmt::new(HirStmtKind::Continue, stmt.span),

        StatementKind::Block(b) => {
            let hb = block::convert(ctx, b);
            HirStmt::new(HirStmtKind::Block(hb), stmt.span)
        }

        StatementKind::If {
            condition,
            then_block,
            else_block,
            else_if,
        } => if_stmt::check(
            ctx,
            condition,
            then_block,
            else_block.as_ref(),
            else_if.as_deref(),
            stmt.span,
        ),

        StatementKind::While { condition, body } => {
            loops::while_stmt(ctx, condition, body, stmt.span)
        }
        StatementKind::DoWhile { body, condition } => {
            loops::do_while(ctx, body, condition, stmt.span)
        }
        StatementKind::ForLoop {
            init,
            condition,
            update,
            body,
        } => loops::for_loop(
            ctx,
            init.as_deref(),
            condition.as_ref(),
            update.as_ref(),
            body,
            stmt.span,
        ),
        StatementKind::ForOf {
            pattern,
            iterable,
            body,
        } => loops::for_of(ctx, pattern, iterable, body, stmt.span),
        StatementKind::ForIn {
            pattern,
            iterable,
            body,
        } => loops::for_in(ctx, pattern, iterable, body, stmt.span),

        StatementKind::Switch {
            value,
            cases,
            default,
        } => switch::check(ctx, value, cases, default.as_ref(), stmt.span),

        // Variants not yet converted fall through to an Error
        // placeholder. Each subsequent commit replaces one of these.
        _ => error_placeholder(ctx, stmt),
    }
}

/// Emit a statement whose payload is `HirExpr::Error`. Used for
/// variants that have not been wired yet.
pub(super) fn error_placeholder(ctx: &mut SemaCtx, stmt: &AstStatement) -> HirStmt {
    let err = HirExpr::error(ctx.alloc_hir_node_id(), stmt.span, HirType::Unit);
    HirStmt::new(HirStmtKind::Expression(err), stmt.span)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind};
    use axle_common::{NodeId, Span};
    use axle_hir::HirExprKind;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int_stmt(v: i64) -> AstStatement {
        AstStatement::new(
            StatementKind::Expression(Expression::new(
                ExpressionKind::IntLiteral(v),
                sp(),
                NodeId::new(0),
            )),
            sp(),
            NodeId::new(0),
        )
    }

    #[test]
    fn expression_stmt_routes_to_expression_kind() {
        let mut ctx = SemaCtx::new();
        let hir = convert_statement(&mut ctx, &int_stmt(7));
        let HirStmtKind::Expression(e) = hir.kind else {
            panic!("expected Expression");
        };
        assert!(matches!(e.kind, HirExprKind::IntLiteral(7)));
    }

    #[test]
    fn break_continue_are_mapped_directly() {
        let mut ctx = SemaCtx::new();
        let br = AstStatement::new(StatementKind::Break, sp(), NodeId::new(0));
        let co = AstStatement::new(StatementKind::Continue, sp(), NodeId::new(0));
        assert!(matches!(
            convert_statement(&mut ctx, &br).kind,
            HirStmtKind::Break
        ));
        assert!(matches!(
            convert_statement(&mut ctx, &co).kind,
            HirStmtKind::Continue
        ));
    }

    #[test]
    fn unimplemented_variant_falls_through_to_error() {
        let mut ctx = SemaCtx::new();
        let throw_stmt = AstStatement::new(
            StatementKind::Throw(Expression::new(
                ExpressionKind::IntLiteral(1),
                sp(),
                NodeId::new(0),
            )),
            sp(),
            NodeId::new(0),
        );
        let hir = convert_statement(&mut ctx, &throw_stmt);
        let HirStmtKind::Expression(e) = hir.kind else {
            panic!("expected placeholder Expression");
        };
        assert!(matches!(e.kind, HirExprKind::Error));
    }
}
