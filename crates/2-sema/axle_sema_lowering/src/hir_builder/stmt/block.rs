//! AST `Block` → HIR `HirBlock`.
//!
//! A block is a sequence of statements with its own lexical scope:
//! push a fresh scope frame, convert each statement, pop.
//!
//! If the trailing statement is a `StatementKind::Expression` that
//! isn't punctuated with a semicolon, we lift it into the block's
//! `result` slot (invariant I11). This makes block-as-expression
//! reach the right type — `fn f() : i32 { 1 + 1 }` produces an
//! `I32`-typed block body instead of a silent `Unit` fall-through.

use axle_hir_core::ty::HirType;

use axle_ast::statement::{Block as AstBlock, Statement as AstStatement, StatementKind};
use axle_hir::stmt::{HirBlock, HirStmt};

use super::{convert_statement_seq, release_slot};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::coerce::into_slot::{lower_into_slot, SlotKind};
use crate::hir_builder::expr::convert_expression;

pub(crate) fn convert(ctx: &mut LowerCtx, block: &AstBlock) -> HirBlock {
    convert_with_tail_slot(ctx, block, None)
}

/// [`convert`] for a block whose value is stored into a slot of a known type
/// (an `expr catch` handler): the trailing expression is lowered in the shape
/// that slot asks for, so an untyped literal takes the slot's width instead of
/// its default one.
pub(crate) fn convert_into_slot(
    ctx: &mut LowerCtx,
    block: &AstBlock,
    slot_ty: &HirType,
) -> HirBlock {
    convert_with_tail_slot(ctx, block, Some(slot_ty))
}

fn convert_with_tail_slot(
    ctx: &mut LowerCtx,
    block: &AstBlock,
    tail_slot: Option<&HirType>,
) -> HirBlock {
    // Split the AST statements into leading stmts plus an optional trailing
    // expression when the last statement is an unpunctuated expression. The AST
    // carries no "had semicolon" flag, so any trailing expression is lifted
    // conservatively; a side-effect-only statement still reaches here as
    // `HirStmtKind::Expression` inside the list (the last one merely relocated
    // to `result`).
    let (stmts_in, tail_in) = split_trailing_expr(block);

    let (stmts, result) = ctx.with_scope(|ctx| {
        let (stmts, terminated) = lower_stmts_with_dead_code_check(ctx, stmts_in);
        let result = tail_in.map(|e| {
            // A trailing block-value expression sitting after an
            // unconditional terminator is just as unreachable as a
            // punctuated statement would be — `{ return; 42 }` must
            // flag E0021 exactly like `{ return; 42; }` does.
            if terminated {
                ctx.err(SemanticError::unreachable_code(e.span));
            }
            match tail_slot {
                Some(slot_ty) => lower_into_slot(ctx, e, Some(slot_ty), SlotKind::Binding),
                None => convert_expression(ctx, e),
            }
        });
        (stmts, result)
    });

    match result {
        Some(r) => HirBlock::with_result(stmts, r, block.span),
        None => HirBlock::new(stmts, block.span),
    }
}

/// [`convert`] for a block whose value nobody reads: a `try`, `catch` or
/// `finally` body, an `if` or loop body, a plain or `unsafe` block, a `void`
/// function body.
///
/// The lowering lifts a block's last expression into `result` whether or not a
/// `;` follows it. Left there, a discarded owned call result (`l.removeAt(0);`)
/// is never seen by the statement walk that names it, and leaks. Moving the
/// tail onto the statement list makes it a statement like every other one. A
/// block in value position (an `expr catch` handler, a block expression, a
/// lambda or non-`void` function body) keeps [`convert`].
pub(crate) fn convert_as_statement(ctx: &mut LowerCtx, block: &AstBlock) -> HirBlock {
    let mut lowered = convert(ctx, block);
    lowered.settle_result_as_statement(|_| true);
    lowered
}

/// Lower each AST statement in order. Once an unconditional
/// terminator (`return`, `throw`, `break`, `continue`) has fired,
/// every remaining statement gets an `E0021 unreachable_code`
/// diagnostic but is still lowered — keeping the lowering live on
/// the dead tail lets *other* errors (undefined variables, type
/// mismatches) surface in one compile rather than only after the
/// user fixes the unreachable warning first.
///
/// Returns the lowered statements plus whether an unconditional
/// terminator fired, so the caller can extend the same E0021 verdict
/// onto a trailing block-value expression.
fn lower_stmts_with_dead_code_check(
    ctx: &mut LowerCtx,
    ast_stmts: &[AstStatement],
) -> (Vec<HirStmt>, bool) {
    let mut out = Vec::with_capacity(ast_stmts.len());
    let mut terminated = false;
    for ast_stmt in ast_stmts {
        if terminated {
            ctx.err(SemanticError::unreachable_code(ast_stmt.span));
        }
        out.extend(convert_statement_seq(ctx, ast_stmt));
        if is_ast_terminator(ast_stmt) {
            terminated = true;
        }
    }
    (out, terminated)
}

/// `true` iff `stmt` unconditionally exits its enclosing block —
/// the same set of shapes the codegen treats as terminators.
/// One function so the set of terminating shapes is spelled once.
fn is_ast_terminator(stmt: &AstStatement) -> bool {
    matches!(
        stmt.kind,
        StatementKind::Return(_)
            | StatementKind::Throw(_)
            | StatementKind::Break
            | StatementKind::Continue,
    )
}

/// Split a block's statement list into `(leading, trailing_expr)`.
/// Only peels the last statement when it's an
/// `Expression(e)` — returns / breaks / declarations stay in the
/// leading list.
fn split_trailing_expr(
    block: &AstBlock,
) -> (
    &[axle_ast::statement::Statement],
    Option<&axle_ast::expression::Expression>,
) {
    let stmts = block.statements.as_slice();
    let Some(last) = stmts.last() else {
        return (stmts, None);
    };
    match &last.kind {
        // A statement-only intrinsic has no value, so it is never the block's
        // trailing expression. Parked as one it reaches `convert_expression`,
        // which knows nothing about it and reports a call to an undefined
        // function — so it would work everywhere except last in its block.
        StatementKind::Expression(e) if release_slot::is_release_slot(e) => (stmts, None),
        StatementKind::Expression(e) => (&stmts[..stmts.len() - 1], Some(e)),
        _ => (stmts, None),
    }
}

#[cfg(test)]
mod tests {
    use axle_common::NodeId;
    use axle_diagnostics::Span;

    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::statement::{Statement, StatementKind};
    use axle_ast::types::AxleType;

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn empty_block_converts_to_empty_hir_block() {
        let mut ctx = LowerCtx::new();
        let b = AstBlock::empty(sp());
        let hb = convert(&mut ctx, &b);
        assert!(hb.stmts.is_empty());
        assert!(hb.result.is_none());
    }

    #[test]
    fn statements_are_converted_in_order() {
        let mut ctx = LowerCtx::new();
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

    fn trailing_int_block() -> AstBlock {
        let tail = Statement::new(
            StatementKind::Expression(Expression::new(
                ExpressionKind::IntLiteral(5),
                sp(),
                NodeId::new(0),
            )),
            sp(),
            NodeId::new(0),
        );
        AstBlock::new(vec![tail], sp())
    }

    #[test]
    fn test_convert_parks_the_trailing_expression_in_result() {
        let mut ctx = LowerCtx::new();
        let hb = convert(&mut ctx, &trailing_int_block());
        assert!(hb.result.is_some());
        assert!(hb.stmts.is_empty());
    }

    #[test]
    fn test_convert_as_statement_moves_the_trailing_expression_to_the_statements() {
        let mut ctx = LowerCtx::new();
        let hb = convert_as_statement(&mut ctx, &trailing_int_block());
        assert!(hb.result.is_none());
        assert!(matches!(
            hb.stmts.as_slice(),
            [HirStmt {
                kind: axle_hir::stmt::HirStmtKind::Expression(_),
                ..
            }]
        ));
    }

    #[test]
    fn trailing_expr_after_terminator_is_unreachable() {
        // `{ return; 42 }` — the trailing block-value `42` sits after an
        // unconditional `return`, so it must flag E0021 exactly like the
        // punctuated `{ return; 42; }` form does.
        let mut ctx = LowerCtx::new();
        let ret = Statement::new(StatementKind::Return(None), sp(), NodeId::new(0));
        let tail = Statement::new(
            StatementKind::Expression(Expression::new(
                ExpressionKind::IntLiteral(42),
                sp(),
                NodeId::new(0),
            )),
            sp(),
            NodeId::new(0),
        );
        let b = AstBlock::new(vec![ret, tail], sp());
        let _ = convert(&mut ctx, &b);
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0021),
            "a trailing expression after `return` must emit E0021, got {:?}",
            ctx.errors
        );
    }

    #[test]
    fn block_pops_its_scope_on_exit() {
        use axle_ast::declaration::{Mutability, VariableDecl};

        use crate::hir_builder::stmt::var_decl;

        let mut ctx = LowerCtx::new();
        // Simulate a block containing a `let x: i32 = ...` statement.
        let decl = VariableDecl {
            name: "x".into(),
            var_type: Some(AxleType::I32),
            initializer: None,
            mutability: Mutability::Mutable,
            span: sp(),
        };
        ctx.fn_ctx.scope.push();
        let _ = var_decl::check(&mut ctx, &decl, sp());
        assert!(ctx.fn_ctx.scope.lookup("x").is_some());
        ctx.fn_ctx.scope.pop();
        // After the block's scope is popped, `x` is not
        // reachable.
        assert!(ctx.fn_ctx.scope.lookup("x").is_none());
    }
}

/// Whole-front-end cases: a block in statement position yields to nobody, so
/// its last expression is a statement and its `result` is empty.
#[cfg(test)]
mod statement_position_tests {
    use axle_hir::program::HirProgram;
    use axle_hir::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind};

    use crate::tests::{analyze_code_recovering, user_fn};

    const FAILURE: &str = "exception Failure {}\n";

    /// The lowered program whose `run` holds `main_body` beside a trivial entry point, which must be accepted.
    fn lowered(main_body: &str) -> HirProgram {
        let source = format!(
            "{FAILURE}fn run(c : bool) : void {{ {main_body} }}\nfn main() : i32 {{ return 0; }}\n"
        );
        let (program, errors) = analyze_code_recovering(&source);
        assert!(errors.is_empty(), "{errors:?}: {source}");
        program
    }

    /// The `index`-th statement of `run`'s body.
    fn main_statement(program: &HirProgram, index: usize) -> &HirStmtKind {
        let Some(stmt) = user_fn(program, "run").body.stmts.get(index) else {
            panic!("`run` has no statement {index}");
        };
        &stmt.kind
    }

    fn assert_tail_is_a_statement(block: &HirBlock, site: &str) {
        assert!(block.result.is_none(), "{site}: the tail is still a result");
        let last = block.stmts.last().map(|s| &s.kind);
        assert!(
            matches!(last, Some(HirStmtKind::Expression(_))),
            "{site}: the tail is not the last statement, got {last:?}"
        );
    }

    #[test]
    fn test_if_branches_hold_their_tail_as_a_statement() {
        let program = lowered("if (c) { println(1); } else { println(2); }");
        let HirStmtKind::If(branch) = main_statement(&program, 0) else {
            panic!("expected an if");
        };
        assert_tail_is_a_statement(&branch.then_block, "then");
        let Some(HirElse::Block(otherwise)) = &branch.else_arm else {
            panic!("expected an else block");
        };
        assert_tail_is_a_statement(otherwise, "else");
    }

    #[test]
    fn test_loop_bodies_hold_their_tail_as_a_statement() {
        let program = lowered("while (c) { println(1); } do { println(2); } while (c);");
        let HirStmtKind::While(looping) = main_statement(&program, 0) else {
            panic!("expected a while");
        };
        assert_tail_is_a_statement(&looping.body, "while");
        let HirStmtKind::DoWhile(looping) = main_statement(&program, 1) else {
            panic!("expected a do-while");
        };
        assert_tail_is_a_statement(&looping.body, "do-while");
    }

    #[test]
    fn test_plain_block_holds_its_tail_as_a_statement() {
        let program = lowered("{ println(1); }");
        let HirStmtKind::Block(inner) = main_statement(&program, 0) else {
            panic!("expected a block");
        };
        assert_tail_is_a_statement(inner, "block");
    }

    #[test]
    fn test_try_catch_finally_hold_their_tail_as_a_statement() {
        let program = lowered(
            "try { println(1); } catch e : Failure { println(2); } finally { println(3); }",
        );
        let HirStmtKind::TryCatch(guarded) = main_statement(&program, 0) else {
            panic!("expected a try");
        };
        let [HirStmt {
            kind: HirStmtKind::TryCatch(handled),
            ..
        }] = guarded.try_block.stmts.as_slice()
        else {
            panic!("the handler is guarded by the finally");
        };
        assert_tail_is_a_statement(&handled.try_block, "try");
        assert_tail_is_a_statement(&handled.catches[0].body, "catch");
        let Some(finally) = &guarded.finally_block else {
            panic!("expected a finally block");
        };
        assert_tail_is_a_statement(finally, "finally");
    }

    /// The handler of `expr catch` is the expression's value, so it is the one
    /// block here whose tail must stay a result.
    #[test]
    fn test_expression_catch_still_takes_its_handler_value() {
        let source = format!(
            "{FAILURE}fn read() : i32 ! Failure {{ throw Failure(); }}\nfn main() : i32 {{ let a : i32 = read() catch e {{ 99; }}; return a; }}\n"
        );
        let (_, errors) = analyze_code_recovering(&source);
        assert!(errors.is_empty(), "{errors:?}");
    }
}
