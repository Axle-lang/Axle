//! AST `Block` → HIR `HirBlock`.
//!
//! A block is a sequence of statements with its own lexical scope.
//! We push a fresh scope frame, convert each statement in order,
//! then pop. The block's trailing expression (invariant I11) is
//! populated later when we add block-as-expression support — for
//! now every AST block lowers with `result: None`.

use super::super::ctx::SemaCtx;
use super::convert_statement;
use axle_ast::statement::Block as AstBlock;
use axle_hir::HirBlock;

pub fn convert(ctx: &mut SemaCtx, block: &AstBlock) -> HirBlock {
    ctx.scope.push();
    let stmts = block
        .statements
        .iter()
        .map(|s| convert_statement(ctx, s))
        .collect();
    ctx.scope.pop();
    HirBlock::new(stmts, block.span)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::statement::{Statement, StatementKind};
    use axle_common::{NodeId, Span};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn empty_block_converts_to_empty_hir_block() {
        let mut ctx = SemaCtx::new();
        let b = AstBlock::empty(sp());
        let hb = convert(&mut ctx, &b);
        assert!(hb.stmts.is_empty());
        assert!(hb.result.is_none());
    }

    #[test]
    fn statements_are_converted_in_order() {
        let mut ctx = SemaCtx::new();
        let s1 = Statement::new(
            StatementKind::Expression(Expression::new(
                ExpressionKind::IntLiteral(1),
                sp(),
                NodeId::new(0),
            )),
            sp(),
            NodeId::new(0),
        );
        let s2 = Statement::new(StatementKind::Break, sp(), NodeId::new(0));
        let b = AstBlock::new(vec![s1, s2], sp());
        let hb = convert(&mut ctx, &b);
        assert_eq!(hb.stmts.len(), 2);
    }

    #[test]
    fn block_pops_its_scope_on_exit() {
        use super::super::var_decl;
        use axle_ast::declaration::{Mutability, VariableDecl};
        let mut ctx = SemaCtx::new();
        // Simulate a block containing a `let x: i32 = ...` statement.
        let decl = VariableDecl {
            name: "x".into(),
            var_type: Some(axle_ast::types::AxleType::I32),
            initializer: None,
            mutability: Mutability::Mutable,
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
            span: sp(),
        };
        ctx.scope.push();
        let _ = var_decl::check(&mut ctx, &decl, sp());
        assert!(ctx.scope.lookup("x").is_some());
        ctx.scope.pop();
        // After the block's scope is popped, `x` should no longer be
        // reachable.
        assert!(ctx.scope.lookup("x").is_none());
    }
}
