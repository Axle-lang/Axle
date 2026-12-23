use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirAwait, HirAwaitTimeout, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirLocal};
use axle_hir::stmt::{HirElse, HirStmt, HirStmtKind, HirVariableDecl};

use crate::error::{ErrorCode, SemanticError};
use crate::hir_analyses::shared::handle_flow::{self, ParamSummaries};
use crate::hir_checks::test_support::fn_with_locals as fn_with;
use crate::tests::analyze_code_recovering;

fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    handle_flow::check_function(&ParamSummaries::new(), f, errors);
}

fn sp() -> Span {
    Span::new(0, 1)
}

fn future_local(id: u32) -> HirLocal {
    HirLocal {
        id: LocalId::new(id),
        name: format!("f{}", id),
        ty: HirType::Future(Box::new(HirType::I32)),
        span: sp(),
        ..Default::default()
    }
}

fn await_local(id: u32) -> HirExpr {
    await_local_at(id, sp())
}

/// Like [`await_local`] but at an explicit span — used where two distinct
/// await sites must NOT collide in the `(binding, span)` dedup set (e.g.
/// sibling ternary branches built by hand, which would otherwise share the
/// same span).
fn await_local_at(id: u32, span: Span) -> HirExpr {
    let fut = HirExpr::new(
        HirNodeId::new(0),
        span,
        HirType::Future(Box::new(HirType::I32)),
        HirExprKind::Local(LocalId::new(id)),
    );
    HirExpr::new(
        HirNodeId::new(0),
        span,
        HirType::I32,
        HirExprKind::Await(HirAwait {
            future: Box::new(fut),
            unwind: Default::default(),
        }),
    )
}

#[test]
fn double_await_emits_e0510() {
    let stmts = vec![
        HirStmt::new(HirStmtKind::Expression(await_local(0)), sp()),
        HirStmt::new(HirStmtKind::Expression(await_local(0)), sp()),
    ];
    let f = fn_with(stmts, vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

fn timeout_local(id: u32) -> HirExpr {
    timeout_local_at(id, sp())
}

/// `f{id}.timeout(1)` — the second consuming form: it drains the same handle
/// `await` does, so the linear-use tracker has to record it too.
fn timeout_local_at(id: u32, span: Span) -> HirExpr {
    timeout_at(id, millis_literal(span), span)
}

fn millis_literal(span: Span) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        span,
        HirType::I32,
        HirExprKind::IntLiteral(1),
    )
}

/// `f{fut_id}.timeout(deadline)` — the deadline is a child of the node exactly
/// as the handle is, and it is an ordinary expression, so a consuming form can
/// be nested in it.
fn timeout_at(fut_id: u32, deadline: HirExpr, span: Span) -> HirExpr {
    let fut = HirExpr::new(
        HirNodeId::new(0),
        span,
        HirType::Future(Box::new(HirType::I32)),
        HirExprKind::Local(LocalId::new(fut_id)),
    );
    HirExpr::new(
        HirNodeId::new(0),
        span,
        HirType::I32,
        HirExprKind::AwaitTimeout(HirAwaitTimeout {
            future: Box::new(fut),
            millis: Box::new(deadline),
            unwind: Default::default(),
        }),
    )
}

/// The consumption is in the **deadline**, not the handle: `f0` is drained by
/// `f1.timeout(...)` nested in its argument, and `await f1` then drains `f1`
/// a second time. A walker that descends the handle alone records only `f0`
/// and lets the second consumption through.
#[test]
fn consumption_in_deadline_emits_e0510() {
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::Expression(timeout_at(
                0,
                timeout_local_at(1, Span::new(0, 1)),
                Span::new(0, 1),
            )),
            sp(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(await_local_at(1, Span::new(2, 3))),
            sp(),
        ),
    ];
    let f = fn_with(stmts, vec![future_local(0), future_local(1)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

#[test]
fn timeout_then_timeout_emits_e0510() {
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::Expression(timeout_local_at(0, Span::new(0, 1))),
            sp(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(timeout_local_at(0, Span::new(2, 3))),
            sp(),
        ),
    ];
    let f = fn_with(stmts, vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

#[test]
fn timeout_then_await_emits_e0510() {
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::Expression(timeout_local_at(0, Span::new(0, 1))),
            sp(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(await_local_at(0, Span::new(2, 3))),
            sp(),
        ),
    ];
    let f = fn_with(stmts, vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

#[test]
fn await_then_timeout_emits_e0510() {
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::Expression(await_local_at(0, Span::new(0, 1))),
            sp(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(timeout_local_at(0, Span::new(2, 3))),
            sp(),
        ),
    ];
    let f = fn_with(stmts, vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

#[test]
fn single_timeout_is_clean() {
    let stmts = vec![HirStmt::new(
        HirStmtKind::Expression(timeout_local(0)),
        sp(),
    )];
    let f = fn_with(stmts, vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert!(errors.is_empty(), "{:?}", errors);
}

#[test]
fn single_await_is_clean() {
    let stmts = vec![HirStmt::new(HirStmtKind::Expression(await_local(0)), sp())];
    let f = fn_with(stmts, vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert!(errors.is_empty(), "{:?}", errors);
}

#[test]
fn awaits_on_distinct_futures_are_clean() {
    let stmts = vec![
        HirStmt::new(HirStmtKind::Expression(await_local(0)), sp()),
        HirStmt::new(HirStmtKind::Expression(await_local(1)), sp()),
    ];
    let f = fn_with(stmts, vec![future_local(0), future_local(1)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert!(errors.is_empty(), "{:?}", errors);
}

fn bool_lit() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::Bool,
        HirExprKind::BoolLiteral(true),
    )
}

fn await_stmt(id: u32) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(await_local(id)), sp())
}

/// `if c { await x } else { await x }` — the two awaits are on
/// mutually-exclusive paths, so this must NOT fire E0510 (a function-global
/// tracker would mis-report it as a double await).
#[test]
fn await_in_disjoint_if_branches_is_clean() {
    use axle_hir::stmt::{HirBlock, HirIfStmt};
    let if_stmt = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: bool_lit(),
            then_block: HirBlock::new(vec![await_stmt(0)], sp()),
            else_arm: Some(HirElse::Block(HirBlock::new(vec![await_stmt(0)], sp()))),
        }),
        sp(),
    );
    let f = fn_with(vec![if_stmt], vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert!(errors.is_empty(), "{:?}", errors);
}

/// `await x; if c { await x }` — `x` is awaited unconditionally before the
/// branch, so the await inside the branch is a genuine double-await on every
/// path that enters it.
#[test]
fn await_then_await_in_branch_emits_e0510() {
    use axle_hir::stmt::{HirBlock, HirIfStmt};
    let if_stmt = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: bool_lit(),
            then_block: HirBlock::new(vec![await_stmt(0)], sp()),
            else_arm: None,
        }),
        sp(),
    );
    let f = fn_with(vec![await_stmt(0), if_stmt], vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

/// `if c { await x } else { await x }; await x` — `x` is awaited on every path
/// through the `if`, so the trailing await is a genuine double-await: the
/// branch results must merge (intersect) to keep `x` consumed past the join.
#[test]
fn await_after_both_branches_consume_emits_e0510() {
    use axle_hir::stmt::{HirBlock, HirIfStmt};
    let if_stmt = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: bool_lit(),
            then_block: HirBlock::new(vec![await_stmt(0)], sp()),
            else_arm: Some(HirElse::Block(HirBlock::new(vec![await_stmt(0)], sp()))),
        }),
        sp(),
    );
    let f = fn_with(vec![if_stmt, await_stmt(0)], vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

fn while_loop(body: Vec<HirStmt>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::While(axle_hir::stmt::HirWhileStmt {
            condition: bool_lit(),
            body: axle_hir::stmt::HirBlock::new(body, sp()),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    )
}

/// `while (c) { await x; }` — the loop may run more than once, and the second
/// iteration awaits the already-drained entry. Must fire E0510 exactly once
/// (the loop-body replay is deduped).
#[test]
fn await_in_while_loop_emits_e0510() {
    let f = fn_with(vec![while_loop(vec![await_stmt(0)])], vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

/// `while (c) { await x; break; }` — the body never reaches its back edge, so
/// there is no second iteration to consume `x` again.
#[test]
fn await_then_break_in_while_loop_is_clean() {
    let f = fn_with(
        vec![while_loop(vec![
            await_stmt(0),
            HirStmt::new(HirStmtKind::Break, sp()),
        ])],
        vec![future_local(0)],
    );
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert!(errors.is_empty(), "{:?}", errors);
}

/// `let t = <handle>` — the declaration a loop body re-enters.
fn future_decl(id: u32) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(id),
            name: format!("f{}", id),
            ty: HirType::Future(Box::new(HirType::I32)),
            init: None,
            mutability: Mutability::Mutable,
        }),
        sp(),
    )
}

/// `while (c) { let t = spawn f(); await t; }` — the declaration runs again on
/// every iteration, so the handle the second iteration awaits is a new one,
/// not the entry the first iteration drained.
#[test]
fn await_of_a_handle_declared_in_the_loop_body_is_clean() {
    let f = fn_with(
        vec![while_loop(vec![future_decl(0), await_stmt(0)])],
        vec![future_local(0)],
    );
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert!(errors.is_empty(), "{:?}", errors);
}

/// `while (c) { let t = spawn f(); await t; await t; }` — the second await
/// drains the handle the *same* iteration declared, so it is a genuine
/// double-await. The exact count is asserted: forgetting the binding at the
/// declaration must neither silence nor repeat the report.
#[test]
fn second_await_of_a_loop_declared_handle_emits_e0510() {
    // Distinct spans: the dedup is keyed on the span and would merge them.
    let first = HirStmt::new(
        HirStmtKind::Expression(await_local_at(0, Span::new(0, 1))),
        Span::new(0, 1),
    );
    let second = HirStmt::new(
        HirStmtKind::Expression(await_local_at(0, Span::new(2, 3))),
        Span::new(2, 3),
    );
    let f = fn_with(
        vec![while_loop(vec![future_decl(0), first, second])],
        vec![future_local(0)],
    );
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

/// A single `await x` *outside* any loop stays clean — the loop detection must
/// not over-fire on straight-line awaits.
#[test]
fn await_outside_loop_single_is_clean() {
    let f = fn_with(vec![await_stmt(0)], vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert!(errors.is_empty(), "{:?}", errors);
}

/// `if c { await x }; await x` — `x` is awaited on only one path through the
/// `if` (the no-`else` fall-through awaits nothing), so the trailing await is
/// NOT guaranteed to be a second consume and must stay clean.
#[test]
fn await_after_conditional_consume_is_clean() {
    use axle_hir::stmt::{HirBlock, HirIfStmt};
    let if_stmt = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: bool_lit(),
            then_block: HirBlock::new(vec![await_stmt(0)], sp()),
            else_arm: None,
        }),
        sp(),
    );
    let f = fn_with(vec![if_stmt, await_stmt(0)], vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert!(errors.is_empty(), "{:?}", errors);
}

/// `if c { return } else { await x }; await x` — the `then` path leaves, so
/// every path reaching the trailing await drained `x`.
#[test]
fn await_after_the_only_continuing_branch_consumed_emits_e0510() {
    use axle_hir::stmt::{HirBlock, HirIfStmt};
    let if_stmt = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: bool_lit(),
            then_block: HirBlock::new(vec![HirStmt::new(HirStmtKind::Return(None), sp())], sp()),
            else_arm: Some(HirElse::Block(HirBlock::new(vec![await_stmt(0)], sp()))),
        }),
        sp(),
    );
    let f = fn_with(vec![if_stmt, await_stmt(0)], vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
}

fn do_while_loop(body: Vec<HirStmt>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::DoWhile(axle_hir::stmt::HirDoWhileStmt {
            body: axle_hir::stmt::HirBlock::new(body, sp()),
            condition: bool_lit(),
            meta: Default::default(),
        }),
        sp(),
    )
}

/// `do { await x; } while (c);` — a `do-while` body also replays (the loop
/// always runs at least once, and may run again), so a single `await x`
/// inside it is a genuine second-iteration double-await exactly like `while`.
#[test]
fn await_in_do_while_loop_emits_e0510() {
    let f = fn_with(
        vec![do_while_loop(vec![await_stmt(0)])],
        vec![future_local(0)],
    );
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

fn for_loop(update_awaits: bool, body: Vec<HirStmt>) -> HirStmt {
    let update = update_awaits.then(|| await_local(0));
    HirStmt::new(
        HirStmtKind::ForLoop(axle_hir::stmt::HirForLoopStmt {
            init: None,
            condition: None,
            update,
            body: axle_hir::stmt::HirBlock::new(body, sp()),
            meta: Default::default(),
            bounds_prechecks: Vec::new(),
        }),
        sp(),
    )
}

/// `for (;;) { await x; }` — the C-style for-loop body replays twice exactly
/// like `while`/`do-while`, so a single `await x` inside it is a
/// second-iteration double-await.
#[test]
fn await_in_for_loop_body_emits_e0510() {
    let f = fn_with(
        vec![for_loop(false, vec![await_stmt(0)])],
        vec![future_local(0)],
    );
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

/// `for (; ; await t) { }` — the `update` clause runs every iteration just
/// like the body, so an await there is replayed exactly like a body await and
/// must also fire E0510.
#[test]
fn await_in_for_loop_update_emits_e0510() {
    let f = fn_with(vec![for_loop(true, vec![])], vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

fn for_of_loop(body: Vec<HirStmt>) -> HirStmt {
    use axle_hir::stmt::HirForPattern;
    HirStmt::new(
        HirStmtKind::ForOf(axle_hir::stmt::HirForOfStmt {
            pattern: HirForPattern::Identifier(LocalId::new(99)),
            iterable: bool_lit(),
            body: axle_hir::stmt::HirBlock::new(body, sp()),
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: Default::default(),
        }),
        sp(),
    )
}

/// `for v of iterable { await x; }` — the for-of body replays like every other
/// loop shape; a single `await x` inside it is a second-iteration
/// double-await.
#[test]
fn await_in_for_of_loop_emits_e0510() {
    let f = fn_with(
        vec![for_of_loop(vec![await_stmt(0)])],
        vec![future_local(0)],
    );
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

fn ternary_awaiting_both(id: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I32,
        HirExprKind::Ternary(axle_hir::expr::HirConditional {
            cond: Box::new(bool_lit()),
            // Distinct spans: two hand-built await sites must not collide in
            // the `(binding, span)` dedup set the way two real source awaits
            // never would.
            then_expr: Box::new(await_local_at(id, Span::new(10, 11))),
            else_expr: Box::new(await_local_at(id, Span::new(20, 21))),
        }),
    )
}

/// `c ? await x : await x` — the two branches are mutually exclusive, exactly
/// like an `if`/`else`; awaiting the same future in both arms must stay clean.
#[test]
fn ternary_disjoint_branches_awaiting_same_future_is_clean() {
    let stmt = HirStmt::new(HirStmtKind::Expression(ternary_awaiting_both(0)), sp());
    let f = fn_with(vec![stmt], vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert!(errors.is_empty(), "{:?}", errors);
}

/// `await x; c ? await x : await x` — `x` is awaited unconditionally before
/// the ternary, so both branches read an already-drained entry. Must fire
/// E0510 on both arms.
#[test]
fn ternary_branches_after_unconditional_await_emit_e0510() {
    let stmt = HirStmt::new(HirStmtKind::Expression(ternary_awaiting_both(0)), sp());
    let f = fn_with(vec![await_stmt(0), stmt], vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 2, "{:?}", errors);
    assert!(errors.iter().all(|e| e.code == ErrorCode::E0510));
}

/// `while (await t > 0) { }` — the *condition* re-executes every iteration, so
/// it replays with the body and fires E0510; visited once, the double-drain
/// would be a silent use-after-free.
#[test]
fn await_in_while_condition_emits_e0510() {
    let while_stmt = HirStmt::new(
        HirStmtKind::While(axle_hir::stmt::HirWhileStmt {
            condition: await_local(0),
            body: axle_hir::stmt::HirBlock::new(vec![], sp()),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    let f = fn_with(vec![while_stmt], vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

/// `for (; await t > 0 ;) { }` — same as the `while` condition: the for-loop
/// condition runs on every iteration, so an await there must replay and fire
/// E0510, exactly like the `update` clause already does.
#[test]
fn await_in_for_condition_emits_e0510() {
    let for_stmt = HirStmt::new(
        HirStmtKind::ForLoop(axle_hir::stmt::HirForLoopStmt {
            init: None,
            condition: Some(await_local(0)),
            update: None,
            body: axle_hir::stmt::HirBlock::new(vec![], sp()),
            meta: Default::default(),
            bounds_prechecks: Vec::new(),
        }),
        sp(),
    );
    let f = fn_with(vec![for_stmt], vec![future_local(0)]);
    let mut errors = Vec::new();
    check_function(&f, &mut errors);
    assert_eq!(errors.len(), 1, "{:?}", errors);
    assert_eq!(errors[0].code, ErrorCode::E0510);
}

/// The E0510 count the front end reports for `src`.
fn e0510_count(src: &str) -> usize {
    let (_hir, errors) = analyze_code_recovering(src);
    errors.iter().filter(|e| e.code == ErrorCode::E0510).count()
}

const ID: &str = "fn id(i : i32) : i32 { return i; }\n";

/// A copy names the same handle: draining it through `f` and then `g` is a
/// second consumption.
#[test]
fn test_double_await_through_a_copy_emits_e0510() {
    let src = format!(
        "{ID}fn main() : i32 {{\n\
             var f : Future<i32> = spawn id(1);\n\
             let g : Future<i32> = f;\n\
             var a : i32 = await f;\n\
             var b : i32 = await g;\n\
             return a + b;\n\
         }}\n"
    );
    assert_eq!(e0510_count(&src), 1);
}

/// A function that awaits its parameter on every return drains the handle it
/// is passed; awaiting it again afterwards is a second consumption.
#[test]
fn test_double_await_after_a_draining_call_emits_e0510() {
    let src = format!(
        "{ID}fn eat(f : Future<i32>) : i32 {{ return await f; }}\n\
         fn main() : i32 {{\n\
             var f : Future<i32> = spawn id(1);\n\
             var a : i32 = eat(f);\n\
             var b : i32 = await f;\n\
             return a + b;\n\
         }}\n"
    );
    assert_eq!(e0510_count(&src), 1);
}

/// A callee that may return before awaiting drains nothing for certain.
#[test]
fn test_double_await_after_a_maybe_draining_call_is_clean() {
    let src = format!(
        "{ID}fn maybe(f : Future<i32>, c : bool) : i32 {{\n\
             if (c) {{ return 0; }}\n\
             return await f;\n\
         }}\n\
         fn main() : i32 {{\n\
             var f : Future<i32> = spawn id(1);\n\
             var a : i32 = maybe(f, true);\n\
             var b : i32 = await f;\n\
             return a + b;\n\
         }}\n"
    );
    assert_eq!(e0510_count(&src), 0);
}

/// The same constant element twice, and an element after the whole array was
/// joined, are second consumptions; distinct elements are not.
#[test]
fn test_double_await_of_array_elements_emits_e0510() {
    let src = format!(
        "{ID}fn main() : i32 {{\n\
             let fs : Future<i32>[] = [ spawn id(1), spawn id(2) ];\n\
             var a : i32 = await fs[0];\n\
             var b : i32 = await fs[1];\n\
             var c : i32 = await fs[0];\n\
             return a + b + c;\n\
         }}\n\
         fn joined() : i32 {{\n\
             let fs : Future<i32>[] = [ spawn id(1), spawn id(2) ];\n\
             let r : i32[] = await Future::all(fs);\n\
             let r2 : i32[] = await Future::all(fs);\n\
             let x : i32 = await fs[0];\n\
             return r[0] + r2[0] + x;\n\
         }}\n"
    );
    assert_eq!(e0510_count(&src), 3);
}

/// `await Future::all(fs)` twice: the first join drains every element handle, so the
/// second consumes slots the runtime already released. The join normalises
/// its operand to a single-spread `ArrayConcat`, which the element walk must
/// see through — otherwise neither join records a consumption.
#[test]
fn test_double_await_all_emits_e0510() {
    let src = format!(
        "{ID}fn main() : i32 {{\n\
             let fs : Future<i32>[] = [ spawn id(1), spawn id(2) ];\n\
             let r : i32[] = await Future::all(fs);\n\
             let r2 : i32[] = await Future::all(fs);\n\
             return r[0] + r2[0];\n\
         }}\n"
    );
    assert_eq!(e0510_count(&src), 1);
}

/// A single `await Future::all(fs)` drains the array's elements once; nothing is
/// consumed twice.
#[test]
fn test_single_await_all_is_clean() {
    let src = format!(
        "{ID}fn main() : i32 {{\n\
             let fs : Future<i32>[] = [ spawn id(1), spawn id(2) ];\n\
             let r : i32[] = await Future::all(fs);\n\
             return r[0];\n\
         }}\n"
    );
    assert_eq!(e0510_count(&src), 0);
}

/// The `Future::all(fs)` spelling mints the same join and drains the same
/// elements; a second mint is a second consumption.
#[test]
fn test_double_async_all_call_emits_e0510() {
    let src = format!(
        "{ID}fn main() : i32 {{\n\
             let fs : Future<i32>[] = [ spawn id(1), spawn id(2) ];\n\
             let r : Future<i32[]> = Future::all(fs);\n\
             let r2 : Future<i32[]> = Future::all(fs);\n\
             var a : i32[] = await r;\n\
             var b : i32[] = await r2;\n\
             return a[0] + b[0];\n\
         }}\n"
    );
    assert_eq!(e0510_count(&src), 1);
}

/// Each `for … of` iteration binds a fresh element: awaiting it is one
/// consumption per handle.
#[test]
fn test_await_of_each_for_of_element_is_clean() {
    let src = format!(
        "{ID}fn main() : i32 {{\n\
             let fs : Future<i32>[] = [ spawn id(1), spawn id(2) ];\n\
             var t : i32 = 0;\n\
             for (f of fs) {{ t = t + await f; }}\n\
             return t;\n\
         }}\n"
    );
    assert_eq!(e0510_count(&src), 0);
}

/// Source-level refusals of a second await, through the real front end.
#[cfg(test)]
mod source_tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    const AWAIT_TWICE: &str = r#"
fn work() : i32 {
    return 42;
}
fn main() : void {
    let f : Future<i32> = spawn work();
    let a : i32 = await f;
    let b : i32 = await f;
    println(a + b);
}
"#;

    const AWAIT_ONCE: &str = r#"
fn work() : i32 {
    return 42;
}
fn main() : void {
    let f : Future<i32> = spawn work();
    let a : i32 = await f;
    println(a);
}
"#;

    #[test]
    fn test_double_await_second_await_of_a_handle_is_e0510() {
        assert_eq!(refusals(AWAIT_TWICE), vec![ErrorCode::E0510]);
    }

    #[test]
    fn test_double_await_single_await_of_a_handle_is_accepted() {
        assert!(accepts(AWAIT_ONCE), "{:?}", refusals(AWAIT_ONCE));
    }

    /// The loop body replays, so the second iteration awaits the handle the first
    /// one drained; the handle is declared outside the loop and never renewed.
    #[test]
    fn test_double_await_in_a_loop_on_an_outer_handle_is_e0510() {
        const AWAIT_IN_LOOP: &str = r#"
fn work() : i32 {
    return 42;
}
fn main() : i32 {
    let f : Future<i32> = spawn work();
    var i : i32 = 0;
    while (i < 2) {
        let a : i32 = await f;
        i = i + 1;
    }
    return 0;
}
"#;
        let codes = refusals(AWAIT_IN_LOOP);
        assert!(codes.contains(&ErrorCode::E0510), "{codes:?}");
    }

    /// An assignment of a fresh launch mints a new handle into the local, so the
    /// await after it drains a handle nothing drained before.
    #[test]
    fn test_await_of_a_local_reassigned_to_a_fresh_launch_is_accepted() {
        const REASSIGNED_LAUNCH: &str = r#"
fn work() : i32 {
    return 42;
}
fn main() : i32 {
    var f : Future<i32> = spawn work();
    let a : i32 = await f;
    f = spawn work();
    let b : i32 = await f;
    return a + b;
}
"#;
        assert!(
            accepts(REASSIGNED_LAUNCH),
            "{:?}",
            refusals(REASSIGNED_LAUNCH)
        );
    }

    /// The two arms of an `if` are exclusive, so awaiting the same handle in each
    /// is one consumption on every path.
    #[test]
    fn test_await_in_both_exclusive_branches_is_accepted() {
        const AWAIT_IN_EACH_ARM: &str = r#"
fn work() : i32 {
    return 42;
}
fn pick(c : bool) : i32 {
    let f : Future<i32> = spawn work();
    var a : i32 = 0;
    if (c) {
        a = await f;
    } else {
        a = await f;
    }
    return a;
}
fn main() : i32 {
    return pick(true);
}
"#;
        assert!(
            accepts(AWAIT_IN_EACH_ARM),
            "{:?}",
            refusals(AWAIT_IN_EACH_ARM)
        );
    }

    /// A consumption on one path only does not drain the handle at the join, so
    /// the await after the `if` is not a guaranteed second consumption.
    #[test]
    fn test_await_after_a_conditional_consumption_is_accepted() {
        const AWAIT_AFTER_CONDITIONAL: &str = r#"
fn work() : i32 {
    return 42;
}
fn pick(c : bool) : i32 {
    let f : Future<i32> = spawn work();
    var a : i32 = 0;
    if (c) {
        a = await f;
    }
    let b : i32 = await f;
    return a + b;
}
fn main() : i32 {
    return pick(true);
}
"#;
        assert!(
            accepts(AWAIT_AFTER_CONDITIONAL),
            "{:?}",
            refusals(AWAIT_AFTER_CONDITIONAL)
        );
    }

    /// Both arms consume the handle, so the join leaves it drained and the await
    /// after the `if` is a second consumption on every path.
    #[test]
    fn test_await_after_both_arms_consumed_the_handle_is_e0510() {
        const AWAIT_AFTER_BOTH_ARMS: &str = r#"
fn work() : i32 {
    return 42;
}
fn pick(c : bool) : i32 {
    let f : Future<i32> = spawn work();
    var a : i32 = 0;
    if (c) {
        a = await f;
    } else {
        a = await f;
    }
    let b : i32 = await f;
    return a + b;
}
fn main() : i32 {
    return pick(true);
}
"#;
        let codes = refusals(AWAIT_AFTER_BOTH_ARMS);
        assert!(codes.contains(&ErrorCode::E0510), "{codes:?}");
    }
}
