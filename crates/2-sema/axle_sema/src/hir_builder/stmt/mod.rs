//! AST statement → HIR statement conversion dispatcher.
//!
//! Every `StatementKind` variant routes to a dedicated thematic module.
//! A shape the language forbids inside a block — a nested type, a `let` or
//! `use` declaration, a destructuring binding where one statement is expected —
//! is reported by [`nested::refuse`], which leaves a
//! `HirStmtKind::Expression(HirExpr::Error)` so the surrounding block can still
//! be walked.

pub mod block;
pub mod defer;
pub mod destructure;
pub mod drop_statement;
pub mod exceptions;
pub mod if_stmt;
pub mod loops;
pub mod nested;
pub mod release_slot;
pub mod return_stmt;
pub mod super_call;
pub mod synchronized;
pub mod var_decl;

use axle_ast::{Block as AstBlock, Statement as AstStatement, StatementKind};
use axle_diagnostics::Span;
use axle_hir::{HirStmt, HirStmtKind};

use super::ctx::LowerCtx;
use super::expr;
use crate::error::SemanticError;

/// Convert one AST statement into the HIR statements it becomes.
///
/// All but one shape becomes exactly one, and [`convert_statement`] is the
/// direct route for those. A destructuring binding
/// (`let (a, b) = e;`) is the exception: it lowers to the initialiser's
/// temporary plus one binding per name, which only a position that lowers a
/// *list* can receive. Every such position goes through here.
pub(crate) fn convert_statement_seq(ctx: &mut LowerCtx, stmt: &AstStatement) -> Vec<HirStmt> {
    if let StatementKind::Destructure(d) = &stmt.kind {
        return destructure::lower(ctx, d);
    }
    if let StatementKind::Unsafe(b) = &stmt.kind {
        return lower_unsafe_block(ctx, b, stmt.span);
    }
    vec![convert_statement(ctx, stmt)]
}

/// `unsafe { … }` as the statements it holds when it declares nothing of its
/// own: the marker only raises the `unsafe` depth while the body is lowered, and
/// a nested block would hide those statements from every analysis that reads a
/// definite path (a buffer reassigned inside it would look conditional).
fn lower_unsafe_block(ctx: &mut LowerCtx, b: &AstBlock, span: Span) -> Vec<HirStmt> {
    let mut block = ctx.with_unsafe(|ctx| block::convert(ctx, b));
    // A block in statement position yields to nobody, so its lifted tail is a
    // statement like the others.
    block.settle_result_as_statement(|_| true);
    if block.owns_scope_state() {
        return vec![HirStmt::new(HirStmtKind::Block(block), span)];
    }
    block.stmts
}

/// Convert an AST statement to its HIR counterpart.
pub(crate) fn convert_statement(ctx: &mut LowerCtx, stmt: &AstStatement) -> HirStmt {
    match &stmt.kind {
        StatementKind::VariableDecl(decl) => var_decl::check(ctx, decl, stmt.span),

        // A destructuring binding becomes several HIR statements, so
        // [`convert_statement_seq`] intercepts it wherever a *list* is lowered;
        // reaching here means a single-statement position (a `for` initialiser).
        StatementKind::Destructure(_) => nested::refuse(
            ctx,
            SemanticError::declaration_not_allowed_here("destructuring binding", stmt.span),
            stmt.span,
        ),

        StatementKind::Expression(e) => {
            // `releaseSlot(arr, i)` lowers to a `ReclaimSlot`, which has no
            // value — recognised ahead of the ordinary path so it never becomes
            // a call to a function that does not exist.
            if let Some(release) = release_slot::try_release_slot(ctx, e, stmt.span) {
                return release;
            }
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

        // `unsafe { … }` lowers to an ordinary block — the marker's only effect
        // is sema-side: while its body is lowered the `unsafe` depth is raised so
        // the raw-pointer gates accept `ptr<T>` deref / `i64 ↔ ptr` casts. Codegen
        // never sees the distinction: sema decides, codegen reads.
        StatementKind::Unsafe(b) => {
            let hb = ctx.with_unsafe(|ctx| block::convert(ctx, b));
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

        StatementKind::While {
            condition,
            body,
            vectorize_hint,
        } => loops::while_stmt(ctx, condition, body, *vectorize_hint, stmt.span),
        StatementKind::DoWhile {
            body,
            condition,
            vectorize_hint,
        } => loops::do_while(ctx, body, condition, *vectorize_hint, stmt.span),
        StatementKind::ForLoop {
            init,
            condition,
            update,
            body,
            vectorize_hint,
        } => loops::for_loop(
            ctx,
            loops::ForLoopParts {
                init: init.as_deref(),
                condition: condition.as_ref(),
                update: update.as_ref(),
                body,
                vectorize_hint: *vectorize_hint,
            },
            stmt.span,
        ),
        StatementKind::ForOf {
            pattern,
            iterable,
            body,
            vectorize_hint,
        } => loops::for_of(ctx, pattern, iterable, body, *vectorize_hint, stmt.span),

        StatementKind::Throw(e) => exceptions::throw(ctx, e, stmt.span),
        StatementKind::TryCatch {
            try_block,
            catches,
            finally_block,
        } => exceptions::try_catch(ctx, try_block, catches, finally_block.as_ref(), stmt.span),
        StatementKind::TryResources {
            resources,
            body,
            catches,
            finally_block,
        } => exceptions::try_resources(
            ctx,
            resources,
            body,
            catches,
            finally_block.as_ref(),
            stmt.span,
        ),

        StatementKind::Synchronized { lock, body } => {
            synchronized::synchronized(ctx, lock, body, stmt.span)
        }
        StatementKind::Defer(inner) => defer::defer(ctx, inner, stmt.span),
        StatementKind::Drop(e) => drop_statement::lower(ctx, e, stmt.span),
        StatementKind::SuperCall { args } => super_call::super_call(ctx, args, stmt.span),

        StatementKind::Declaration(decl) => nested::lower(ctx, decl, stmt.span),
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::{Expression, ExpressionKind, Mutability};
    use axle_common::NodeId;
    use axle_diagnostics::Span;
    use axle_hir::HirExprKind;

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int_stmt(v: i128) -> AstStatement {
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
        let mut ctx = LowerCtx::new();
        let hir = convert_statement(&mut ctx, &int_stmt(7));
        let HirStmtKind::Expression(e) = hir.kind else {
            panic!("expected Expression");
        };
        assert!(matches!(e.kind, HirExprKind::IntLiteral(7)));
    }

    #[test]
    fn break_continue_are_mapped_directly() {
        let mut ctx = LowerCtx::new();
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
    fn nested_let_declaration_is_refused_with_a_diagnostic() {
        use axle_ast::declaration::{Declaration, DeclarationKind, VariableDecl};
        let mut ctx = LowerCtx::new();
        let var = VariableDecl {
            name: "x".into(),
            var_type: None,
            initializer: None,
            mutability: Mutability::Immutable,
            span: sp(),
        };
        let decl = Declaration::new(DeclarationKind::Variable(var), sp(), NodeId::new(0));
        let stmt = AstStatement::new(StatementKind::Declaration(decl), sp(), NodeId::new(0));
        let hir = convert_statement(&mut ctx, &stmt);
        let HirStmtKind::Expression(e) = hir.kind else {
            panic!("expected placeholder Expression");
        };
        assert!(matches!(e.kind, HirExprKind::Error));
        let errors = ctx.take_errors();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, ErrorCode::E0705);
    }
}
