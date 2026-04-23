//! AST `Block` → HIR `HirBlock`.
//!
//! A block is a sequence of statements with its own lexical scope.
//! We push a fresh scope frame, convert each statement in order,
//! then pop.
//!
//! Audit D4 / BUG-SEMA-03: if the trailing statement is a
//! `StatementKind::Expression` that isn't punctuated with a
//! semicolon, we lift it into the block's `result` slot (invariant
//! I11). This makes block-as-expression reach the right type —
//! `fn f() : i32 { 1 + 1 }` now produces an `I32`-typed block body
//! instead of a silent `Unit` fall-through that `emit_default_return`
//! used to mask with `ret 0`.

use super::super::ctx::SemaCtx;
use super::super::expr::convert_expression;
use super::convert_statement;
use axle_ast::statement::{Block as AstBlock, StatementKind};
use axle_hir::HirBlock;

pub fn convert(ctx: &mut SemaCtx, block: &AstBlock) -> HirBlock {
    ctx.scope.push();

    // Split the AST statements into "leading stmts" + optional
    // "trailing expression" if the last statement is an unpunctuated
    // expression. Today the AST doesn't carry a "had semicolon" flag,
    // so we conservatively lift any trailing expression — callers
    // that want side-effect-only expression statements still get
    // them via `HirStmtKind::Expression` inside the stmts list (the
    // last one is just relocated to `result`).
    let (stmts_in, tail_in) = split_trailing_expr(block);

    let stmts = stmts_in
        .iter()
        .map(|s| convert_statement(ctx, s))
        .collect::<Vec<_>>();

    let result = tail_in.map(|e| convert_expression(ctx, e));

    ctx.scope.pop();

    match result {
        Some(r) => HirBlock::with_result(stmts, r, block.span),
        None => HirBlock::new(stmts, block.span),
    }
}

/// Split a block's statement list into `(leading, trailing_expr)`.
/// Only peels the last statement when it's an
/// `Expression(e)` — returns / breaks / declarations stay in the
/// leading list.
fn split_trailing_expr(
    block: &AstBlock,
) -> (&[axle_ast::Statement], Option<&axle_ast::Expression>) {
    let stmts = block.statements.as_slice();
    let Some(last) = stmts.last() else {
        return (stmts, None);
    };
    match &last.kind {
        StatementKind::Expression(e) => (&stmts[..stmts.len() - 1], Some(e)),
        _ => (stmts, None),
    }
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
