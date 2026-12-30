//! Termination and jump queries over hand-built blocks.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::CallReturn;

use super::*;
use crate::expr::{
    CallEffect, HirCallExpr, HirCallTarget, HirCastExpr, HirConditional, HirExpr, HirExprKind,
    HirMatch, HirMatchArm, HirNullCoalesce,
};
use crate::pattern::HirPattern;
use crate::stmt::{
    HirCatchClause, HirDoWhileStmt, HirElse, HirForLoopStmt, HirIfStmt, HirSynchronizedStmt,
    HirThrowStmt, HirTryCatchStmt, HirWhileStmt,
};

fn lit(v: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(v),
    )
}

fn wrap(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
}

fn break_stmt() -> HirStmt {
    HirStmt::new(HirStmtKind::Break, Span::dummy())
}

fn return_stmt() -> HirStmt {
    HirStmt::new(HirStmtKind::Return(Some(lit(0))), Span::dummy())
}

fn block_of(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, Span::dummy())
}

fn catch_clause(body: HirBlock) -> HirCatchClause {
    HirCatchClause {
        exception_types: vec![HirType::User(TypeId::new(1))],
        variable: LocalId::new(0),
        variable_name: "e".into(),
        body,
        span: Span::dummy(),
        frame_field: None,
        binding_owned: false,
    }
}

fn try_catch(
    try_block: HirBlock,
    catches: Vec<HirCatchClause>,
    finally_block: Option<HirBlock>,
) -> HirStmt {
    HirStmt::new(
        HirStmtKind::TryCatch(HirTryCatchStmt {
            try_block,
            catches,
            finally_block,
            rethrow: Default::default(),
        }),
        Span::dummy(),
    )
}

fn continue_stmt() -> HirStmt {
    HirStmt::new(HirStmtKind::Continue, Span::dummy())
}

/// A block whose tail statement is a `continue` leaves the join (it
/// jumps to the enclosing loop head, never reaching the code after).
#[test]
fn test_arm_leaves_join_tail_continue_is_true() {
    assert!(block_of(vec![continue_stmt()]).leaves_join());
}

/// A block whose tail statement is a `break` leaves the join.
#[test]
fn test_arm_leaves_join_tail_break_is_true() {
    assert!(block_of(vec![break_stmt()]).leaves_join());
}

/// A block that returns leaves the join (function exit).
#[test]
fn test_arm_leaves_join_return_is_true() {
    assert!(block_of(vec![return_stmt()]).leaves_join());
}

/// A straight-line block that falls through does NOT leave the join —
/// it reaches the merge point and must constrain it.
#[test]
fn test_arm_leaves_join_plain_block_is_false() {
    let e = HirStmt::new(HirStmtKind::Expression(lit(0)), Span::dummy());
    assert!(!block_of(vec![e]).leaves_join());
}

/// A `break` that is not in terminal position (code follows it) does
/// not make the arm leave the join — the trailing code still reaches
/// the merge, so the conservative answer is `false`.
#[test]
fn test_arm_leaves_join_non_terminal_break_is_false() {
    let after = HirStmt::new(HirStmtKind::Expression(lit(0)), Span::dummy());
    assert!(!block_of(vec![break_stmt(), after]).leaves_join());
}

/// A bare `return;` statement terminates.
#[test]
fn test_stmt_terminates_return_is_true() {
    assert!(return_stmt().terminates(TailExpression::FallsThrough));
}

/// A plain expression statement does not terminate.
#[test]
fn test_stmt_terminates_expression_is_false() {
    let e = HirStmt::new(HirStmtKind::Expression(lit(0)), Span::dummy());
    assert!(!e.terminates(TailExpression::FallsThrough));
}

/// `try { return } catch { return }` with no finally: terminates iff
/// the try AND every catch terminate — here both do.
#[test]
fn test_stmt_terminates_try_and_all_catches_return_is_true() {
    let tc = try_catch(
        block_of(vec![return_stmt()]),
        vec![catch_clause(block_of(vec![return_stmt()]))],
        None,
    );
    assert!(tc.terminates(TailExpression::FallsThrough));
}

/// `try { return } catch { /* falls through */ }` with no finally:
/// the catch does not terminate, so the try-catch does not.
#[test]
fn test_stmt_terminates_try_returns_one_catch_falls_through_is_false() {
    let tc = try_catch(
        block_of(vec![return_stmt()]),
        vec![catch_clause(block_of(vec![]))],
        None,
    );
    assert!(!tc.terminates(TailExpression::FallsThrough));
}

/// A `finally` that itself terminates makes the whole try-catch
/// terminate regardless of the try / catch outcome — the finally runs
/// last on every path.
#[test]
fn test_stmt_terminates_finally_returns_is_true() {
    let tc = try_catch(
        block_of(vec![]),
        vec![catch_clause(block_of(vec![]))],
        Some(block_of(vec![return_stmt()])),
    );
    assert!(tc.terminates(TailExpression::FallsThrough));
}

/// A try-catch where neither the try, the catch, nor a (missing)
/// finally terminates does not terminate.
#[test]
fn test_stmt_terminates_try_catch_none_terminate_is_false() {
    let tc = try_catch(block_of(vec![]), vec![catch_clause(block_of(vec![]))], None);
    assert!(!tc.terminates(TailExpression::FallsThrough));
}

/// `while (true) { }` with no reachable `break` diverges — counts as
/// termination (control never falls through).
#[test]
fn test_stmt_terminates_infinite_while_no_break_is_true() {
    let w = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: wrap(HirExprKind::BoolLiteral(true)),
            body: block_of(vec![]),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        Span::dummy(),
    );
    assert!(w.terminates(TailExpression::FallsThrough));
}

/// `while (true) { break; }` can fall through via the break, so it
/// does NOT terminate.
#[test]
fn test_stmt_terminates_infinite_while_with_break_is_false() {
    let w = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: wrap(HirExprKind::BoolLiteral(true)),
            body: block_of(vec![break_stmt()]),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        Span::dummy(),
    );
    assert!(!w.terminates(TailExpression::FallsThrough));
}

/// REGRESSION (block.result blind spot): a `break` reachable only through
/// the loop body's TAIL result expression (`while (true) { { break; } }`
/// where the inner block is the body's `result`, not a statement) must be
/// seen by `HirBlock::can_break` — its sibling `HirBlock::terminates` already
/// threads `block.result`. Missing it mis-classifies the loop as divergent
/// (E0009 suppressed, post-loop drop decs mis-placed → fall off returning
/// undef).
#[test]
fn test_body_can_break_through_tail_result_expression() {
    let break_in_result = wrap(HirExprKind::Block(Box::new(block_of(vec![break_stmt()]))));
    let body = HirBlock::with_result(vec![], break_in_result, Span::dummy());
    assert!(
        body.can_break(),
        "a break in the block's tail result expression must be seen"
    );
}

/// End-to-end: `while (true)` whose body reaches `break` only via its tail
/// result is NOT divergent — it can fall through, so it does not terminate.
#[test]
fn test_stmt_terminates_infinite_while_with_tail_result_break_is_false() {
    let break_in_result = wrap(HirExprKind::Block(Box::new(block_of(vec![break_stmt()]))));
    let w = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: wrap(HirExprKind::BoolLiteral(true)),
            body: HirBlock::with_result(vec![], break_in_result, Span::dummy()),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        Span::dummy(),
    );
    assert!(
        !w.terminates(TailExpression::FallsThrough),
        "a while(true) that can break via its tail result is not divergent"
    );
}

/// `HirBlock::terminates` counts a tail expression as the implicit return
/// under `TailExpression::Exits`, and not under `FallsThrough`.
#[test]
fn test_block_terminates_tail_expr_depends_on_tail_expression() {
    let block = HirBlock::with_result(vec![], lit(0), Span::dummy());
    assert!(block.terminates(TailExpression::Exits));
    assert!(!block.terminates(TailExpression::FallsThrough));
}

/// A `void` tail (`println("x")`) is not a return value: the block falls through.
#[test]
fn test_block_terminates_void_tail_is_false_whatever_the_tail_counts_as() {
    let tail = HirExpr {
        ty: HirType::Unit,
        ..lit(0)
    };
    let block = HirBlock::with_result(vec![], tail, Span::dummy());
    assert!(!block.terminates(TailExpression::Exits));
    assert!(!block.terminates(TailExpression::FallsThrough));
}

#[test]
fn test_is_tail_without_value_asks_for_void_and_for_an_exit() {
    let returning = HirExprKind::Block(Box::new(block_of(vec![return_stmt()])));
    let falling = HirExprKind::Block(Box::new(block_of(vec![])));
    let tail = |ty: HirType, kind: &HirExprKind| {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind.clone())
    };
    assert!(tail(HirType::Unit, &returning).is_tail_without_value());
    assert!(!tail(HirType::Unit, &falling).is_tail_without_value());
    assert!(!tail(HirType::I32, &returning).is_tail_without_value());
}

/// A block-expression whose body contains a `break` at top level.
fn block_with_break() -> HirExpr {
    let block = HirBlock::new(vec![break_stmt()], Span::dummy());
    wrap(HirExprKind::Block(Box::new(block)))
}

fn conditional(then_e: HirExpr, else_e: HirExpr) -> HirConditional {
    HirConditional {
        cond: Box::new(lit(1)),
        then_expr: Box::new(then_e),
        else_expr: Box::new(else_e),
    }
}

/// Whether a `break` of the loop around it is found in `value`, written as the
/// tail of the loop's body.
fn can_break(value: HirExpr) -> bool {
    let mut body = HirBlock::new(vec![], Span::dummy());
    body.result = Some(Box::new(value));
    body.can_break()
}

#[test]
fn test_expr_can_break_plain_literal_is_false() {
    assert!(!can_break(lit(0)));
}

#[test]
fn test_expr_can_break_block_with_break_is_true() {
    assert!(can_break(block_with_break()));
}

#[test]
fn test_expr_can_break_block_without_break_is_false() {
    let block = HirBlock::new(vec![], Span::dummy());
    assert!(!can_break(wrap(HirExprKind::Block(Box::new(block)))));
}

#[test]
fn test_expr_can_break_ternary_then_branch_is_true() {
    let t = conditional(block_with_break(), lit(0));
    assert!(can_break(wrap(HirExprKind::Ternary(t))));
}

#[test]
fn test_expr_can_break_ternary_else_branch_is_true() {
    let c = conditional(lit(0), block_with_break());
    assert!(can_break(wrap(HirExprKind::Ternary(c))));
}

/// The test of a ternary runs on every evaluation, and a jump written in it
/// leaves the loop like any other.
#[test]
fn test_expr_can_break_in_the_test_of_a_ternary_is_true() {
    let choice = HirConditional {
        cond: Box::new(block_with_break()),
        then_expr: Box::new(lit(0)),
        else_expr: Box::new(lit(0)),
    };
    assert!(can_break(wrap(HirExprKind::Ternary(choice))));
}

/// An operand is no branch of its expression, and a jump written in one leaves
/// the loop all the same.
#[test]
fn test_expr_can_break_in_an_operand_of_a_cast_is_true() {
    let cast = HirCastExpr {
        expr: Box::new(block_with_break()),
        to: HirType::I64,
        kind: CastKind::IntWidening,
        narrowing_fit: Default::default(),
        signedness: Default::default(),
    };
    assert!(can_break(wrap(HirExprKind::Cast(cast))));
}

#[test]
fn test_expr_can_break_match_arm_body_is_true() {
    let m = HirMatch {
        scrutinee: Box::new(lit(0)),
        arms: vec![HirMatchArm {
            pattern: HirPattern::Wildcard,
            guard: None,
            body: block_with_break(),
            span: Span::dummy(),
        }],
    };
    assert!(can_break(wrap(HirExprKind::Match(m))));
}

#[test]
fn test_expr_can_break_match_arm_guard_is_true() {
    let m = HirMatch {
        scrutinee: Box::new(lit(0)),
        arms: vec![HirMatchArm {
            pattern: HirPattern::Wildcard,
            guard: Some(block_with_break()),
            body: lit(0),
            span: Span::dummy(),
        }],
    };
    assert!(can_break(wrap(HirExprKind::Match(m))));
}

// A `break` inside either `??` operand must be seen: `NullCoalesce`
// routes through the shared control-flow classifier, so neither
// operand is skipped.
#[test]
fn test_expr_can_break_null_coalesce_lhs_is_true() {
    let nc = HirNullCoalesce {
        lhs: Box::new(block_with_break()),
        rhs: Box::new(lit(0)),
        branchless: false,
    };
    assert!(can_break(wrap(HirExprKind::NullCoalesce(nc))));
}

#[test]
fn test_expr_can_break_null_coalesce_rhs_is_true() {
    let nc = HirNullCoalesce {
        lhs: Box::new(lit(0)),
        rhs: Box::new(block_with_break()),
        branchless: false,
    };
    assert!(can_break(wrap(HirExprKind::NullCoalesce(nc))));
}

#[test]
fn test_expr_can_break_null_coalesce_no_break_is_false() {
    let nc = HirNullCoalesce {
        lhs: Box::new(lit(1)),
        rhs: Box::new(lit(2)),
        branchless: false,
    };
    assert!(!can_break(wrap(HirExprKind::NullCoalesce(nc))));
}

// Integration through `HirBlock::can_break` — the bridge a `while (true)`
// divergence check uses: a statement-position `??` carrying a `break`
// in one operand must surface up the statement walk — the
// statement-level counterpart of the `expr_can_break` check above.
#[test]
fn test_body_can_break_through_null_coalesce_expression_stmt_is_true() {
    let nc = HirNullCoalesce {
        lhs: Box::new(block_with_break()),
        rhs: Box::new(lit(0)),
        branchless: false,
    };
    let body = HirBlock::new(
        vec![HirStmt::new(
            HirStmtKind::Expression(wrap(HirExprKind::NullCoalesce(nc))),
            Span::dummy(),
        )],
        Span::dummy(),
    );
    assert!(body.can_break());
}

// Counterpart negative case: a statement-position `??` with no break in
// either operand does not surface a break.
#[test]
fn test_body_can_break_through_null_coalesce_no_break_is_false() {
    let nc = HirNullCoalesce {
        lhs: Box::new(lit(1)),
        rhs: Box::new(lit(2)),
        branchless: false,
    };
    let body = HirBlock::new(
        vec![HirStmt::new(
            HirStmtKind::Expression(wrap(HirExprKind::NullCoalesce(nc))),
            Span::dummy(),
        )],
        Span::dummy(),
    );
    assert!(!body.can_break());
}

fn call_stmt(returns: CallReturn) -> HirStmt {
    let mut effect = CallEffect::default();
    effect.set_returns(returns);
    let call = HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::Function(FunctionId::new(0)),
        args: vec![lit(1)],
        callee_span: Span::dummy(),
        effect,
    });
    HirStmt::new(HirStmtKind::Expression(wrap(call)), Span::dummy())
}

/// A call stamped `NeverReturns` ends its path: the statement terminates, so a
/// guard clause ending in it leaves the join point.
#[test]
fn test_stmt_terminates_call_that_never_returns_is_true() {
    let stmt = call_stmt(CallReturn::NeverReturns);
    assert!(stmt.terminates(TailExpression::FallsThrough));
    assert!(stmt.leaves_join());
    assert!(block_of(vec![stmt]).leaves_join());
}

/// The same call shape without the stamp falls through, and so does a block
/// that only holds it.
#[test]
fn test_stmt_terminates_call_that_returns_is_false() {
    let stmt = call_stmt(CallReturn::Returns);
    assert!(!stmt.terminates(TailExpression::FallsThrough));
    assert!(!stmt.leaves_join());
    assert!(!block_of(vec![stmt]).leaves_join());
}

/// A call that never returns sitting in the block's tail slot ends the block
/// even when the tail is a fall-through value; an ordinary tail does not.
#[test]
fn test_block_terminates_tail_call_that_never_returns_ends_the_block() {
    let HirStmtKind::Expression(diverging) = call_stmt(CallReturn::NeverReturns).kind else {
        unreachable!("call_stmt builds an expression statement");
    };
    let block = HirBlock::with_result(vec![], diverging.clone(), Span::dummy());
    assert!(block.terminates(TailExpression::FallsThrough));
    assert!(diverging.diverges());
    let plain = HirBlock::with_result(vec![], lit(0), Span::dummy());
    assert!(!plain.terminates(TailExpression::FallsThrough));
}

/// A `match` whose arms are all calls that never return diverges; one arm that
/// returns control breaks it.
#[test]
fn test_diverges_match_of_calls_that_never_return_is_true_only_when_all_arms_do() {
    let arm_of = |returns: CallReturn| {
        let HirStmtKind::Expression(body) = call_stmt(returns).kind else {
            unreachable!("call_stmt builds an expression statement");
        };
        HirMatchArm {
            pattern: HirPattern::Wildcard,
            guard: None,
            body,
            span: Span::dummy(),
        }
    };
    let matching = |arms| {
        wrap(HirExprKind::Match(HirMatch {
            scrutinee: Box::new(lit(0)),
            arms,
        }))
    };
    let all = matching(vec![
        arm_of(CallReturn::NeverReturns),
        arm_of(CallReturn::NeverReturns),
    ]);
    assert!(all.diverges());
    let mixed = matching(vec![
        arm_of(CallReturn::NeverReturns),
        arm_of(CallReturn::Returns),
    ]);
    assert!(!mixed.diverges());
}

/// A never-returning call in the middle of a block ends it exactly as a
/// `return` does: whatever follows is unreachable, so the block terminates.
#[test]
fn test_block_terminates_never_returning_call_before_other_statements_is_true() {
    let after_exit = block_of(vec![
        call_stmt(CallReturn::NeverReturns),
        call_stmt(CallReturn::Returns),
    ]);
    assert!(after_exit.terminates(TailExpression::FallsThrough));
    assert!(after_exit.terminates(TailExpression::Exits));

    let after_return = block_of(vec![return_stmt(), call_stmt(CallReturn::Returns)]);
    assert!(after_return.terminates(TailExpression::FallsThrough));
}

/// The control: the same two calls with the first one returning leave the
/// block live, so the shortcut is the stamp's and not a blanket one.
#[test]
fn test_block_terminates_returning_calls_only_is_false() {
    let block = block_of(vec![
        call_stmt(CallReturn::Returns),
        call_stmt(CallReturn::Returns),
    ]);
    assert!(!block.terminates(TailExpression::FallsThrough));
}

fn if_stmt(then_block: HirBlock, else_arm: Option<HirElse>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: lit(1),
            then_block,
            else_arm,
        }),
        Span::dummy(),
    )
}

fn while_stmt(condition: HirExpr, body: HirBlock) -> HirStmt {
    HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition,
            body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        Span::dummy(),
    )
}

fn do_while_stmt(condition: HirExpr, body: HirBlock) -> HirStmt {
    HirStmt::new(
        HirStmtKind::DoWhile(HirDoWhileStmt {
            body,
            condition,
            meta: Default::default(),
        }),
        Span::dummy(),
    )
}

fn for_stmt(condition: Option<HirExpr>, body: HirBlock) -> HirStmt {
    HirStmt::new(
        HirStmtKind::ForLoop(HirForLoopStmt {
            init: None,
            condition,
            update: None,
            body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        Span::dummy(),
    )
}

fn true_expr() -> HirExpr {
    wrap(HirExprKind::BoolLiteral(true))
}

/// An `if` whose arms both return terminates, so nothing after it is reachable.
#[test]
fn test_stmt_terminates_if_with_both_arms_returning_is_true() {
    let branch = if_stmt(
        block_of(vec![return_stmt()]),
        Some(HirElse::Block(block_of(vec![return_stmt()]))),
    );
    assert!(branch.terminates(TailExpression::FallsThrough));
}

/// Without an `else` the false edge falls through, however the `then` arm ends.
#[test]
fn test_stmt_terminates_if_without_else_is_false_even_when_then_returns() {
    let branch = if_stmt(block_of(vec![return_stmt()]), None);
    assert!(!branch.terminates(TailExpression::FallsThrough));
}

#[test]
fn test_stmt_terminates_else_if_chain_whose_every_arm_returns_is_true() {
    let inner = if_stmt(
        block_of(vec![return_stmt()]),
        Some(HirElse::Block(block_of(vec![return_stmt()]))),
    );
    let chain = if_stmt(
        block_of(vec![return_stmt()]),
        Some(HirElse::ElseIf(Box::new(inner))),
    );
    assert!(chain.terminates(TailExpression::FallsThrough));
}

/// The chain's last `if` has no `else`, so its false edge falls through.
#[test]
fn test_stmt_terminates_else_if_chain_without_final_else_is_false() {
    let inner = if_stmt(block_of(vec![return_stmt()]), None);
    let chain = if_stmt(
        block_of(vec![return_stmt()]),
        Some(HirElse::ElseIf(Box::new(inner))),
    );
    assert!(!chain.terminates(TailExpression::FallsThrough));
}

#[test]
fn test_stmt_terminates_throw_is_true() {
    let throw = HirStmt::new(
        HirStmtKind::Throw(HirThrowStmt {
            value: lit(0),
            thrown_class: None,
            value_owned: false,
            withheld: Vec::new(),
        }),
        Span::dummy(),
    );
    assert!(throw.terminates(TailExpression::FallsThrough));
}

/// `break` leaves the loop, not the function, so it does not end the block.
#[test]
fn test_stmt_terminates_break_is_false() {
    assert!(!break_stmt().terminates(TailExpression::FallsThrough));
}

/// A deferred statement runs at scope exit, so the statement that registers it
/// falls through even when the deferred one returns.
#[test]
fn test_stmt_terminates_defer_of_a_return_is_false() {
    let deferred = HirStmt::new(HirStmtKind::Defer(Box::new(return_stmt())), Span::dummy());
    assert!(!deferred.terminates(TailExpression::FallsThrough));
}

#[test]
fn test_stmt_terminates_synchronized_body_that_returns_is_true() {
    let locked = HirStmt::new(
        HirStmtKind::Synchronized(HirSynchronizedStmt {
            lock: lit(0),
            body: block_of(vec![return_stmt()]),
            exclusion: Default::default(),
        }),
        Span::dummy(),
    );
    assert!(locked.terminates(TailExpression::FallsThrough));
}

#[test]
fn test_stmt_terminates_do_while_true_without_break_is_true() {
    let looping = do_while_stmt(true_expr(), block_of(vec![]));
    assert!(looping.terminates(TailExpression::FallsThrough));
}

/// Only a literal `true` condition diverges; any other condition can exit.
#[test]
fn test_stmt_terminates_do_while_with_a_non_literal_condition_is_false() {
    let looping = do_while_stmt(lit(1), block_of(vec![]));
    assert!(!looping.terminates(TailExpression::FallsThrough));
}

#[test]
fn test_stmt_terminates_for_loop_without_condition_or_break_is_true() {
    let looping = for_stmt(None, block_of(vec![]));
    assert!(looping.terminates(TailExpression::FallsThrough));
}

#[test]
fn test_stmt_terminates_for_loop_without_condition_with_break_is_false() {
    let looping = for_stmt(None, block_of(vec![break_stmt()]));
    assert!(!looping.terminates(TailExpression::FallsThrough));
}

/// A C-style loop with a condition can exit through it, whatever its body does.
#[test]
fn test_stmt_terminates_for_loop_with_a_condition_is_false() {
    let looping = for_stmt(Some(true_expr()), block_of(vec![]));
    assert!(!looping.terminates(TailExpression::FallsThrough));
}

/// `continue` returns to the loop head, so a `while (true)` that only continues
/// never leaves and still diverges.
#[test]
fn test_stmt_terminates_while_true_with_only_a_continue_is_true() {
    let looping = while_stmt(true_expr(), block_of(vec![continue_stmt()]));
    assert!(looping.terminates(TailExpression::FallsThrough));
}

/// The inner loop swallows its own `break`, so the outer `while (true)` still
/// never falls through.
#[test]
fn test_stmt_terminates_while_true_whose_inner_loop_breaks_is_true() {
    let inner = while_stmt(lit(1), block_of(vec![break_stmt()]));
    let outer = while_stmt(true_expr(), block_of(vec![inner]));
    assert!(outer.terminates(TailExpression::FallsThrough));
}

#[test]
fn test_stmt_terminates_while_with_a_non_literal_condition_is_false() {
    let looping = while_stmt(lit(1), block_of(vec![]));
    assert!(!looping.terminates(TailExpression::FallsThrough));
}

/// A `break` in the tail slot of a block leaves the loop, so the block does not
/// terminate the function.
#[test]
fn test_block_terminates_trailing_break_is_false() {
    assert!(!block_of(vec![break_stmt()]).terminates(TailExpression::FallsThrough));
}

/// A `finally` that falls through does not stop the try and catch verdict from
/// deciding the statement.
#[test]
fn test_stmt_terminates_try_and_catch_return_with_falling_finally_is_true() {
    let tc = try_catch(
        block_of(vec![return_stmt()]),
        vec![catch_clause(block_of(vec![return_stmt()]))],
        Some(block_of(vec![])),
    );
    assert!(tc.terminates(TailExpression::FallsThrough));
}

/// A `match` with no arms yields nothing; `all` over no arms would say it
/// diverges, so the empty case must be refused explicitly.
#[test]
fn test_expr_diverges_match_without_arms_is_false() {
    let empty = wrap(HirExprKind::Match(HirMatch {
        scrutinee: Box::new(lit(0)),
        arms: vec![],
    }));
    assert!(!empty.diverges());
}

#[test]
fn test_expr_diverges_block_that_returns_is_true() {
    let body = wrap(HirExprKind::Block(Box::new(block_of(vec![return_stmt()]))));
    assert!(body.diverges());
}

fn arm(body: HirExpr) -> HirMatchArm {
    HirMatchArm {
        pattern: HirPattern::Wildcard,
        guard: None,
        body,
        span: Span::dummy(),
    }
}

fn choice_of(bodies: Vec<HirExpr>) -> HirExpr {
    wrap(HirExprKind::Match(HirMatch {
        scrutinee: Box::new(lit(0)),
        arms: bodies.into_iter().map(arm).collect(),
    }))
}

/// A block that breaks yields nothing to its reader, though the function goes on.
#[test]
fn test_expr_leaves_join_by_a_jump_without_diverging() {
    let leaving = block_with_break();
    assert!(leaving.leaves_join());
    assert!(!leaving.diverges());
}

#[test]
fn test_expr_match_leaves_join_only_when_every_arm_does() {
    assert!(choice_of(vec![block_with_break(), block_with_break()]).leaves_join());
    assert!(!choice_of(vec![block_with_break(), lit(1)]).leaves_join());
    assert!(!choice_of(vec![]).leaves_join());
}
