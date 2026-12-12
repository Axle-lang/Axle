//! The shapes the walk describes to the kernel builder, read back through the
//! predecessor lists the builder produced.
//!
//! Each of these asserts an *edge* rather than an elision, because an edge is
//! what the walk is responsible for: the dominance rule above it is only sound
//! if the graph it reads says what the source does. A missing predecessor makes
//! a block dominate more than it should, which is precisely a guard elided
//! under something that does not run first.

use std::sync::OnceLock;

use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirIfStmt, HirLoopMeta, HirStmt, HirThrowStmt, HirWhileStmt};

use super::*;

fn sp() -> Span {
    Span::new(0, 1)
}

fn lit(n: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::IntLiteral(n),
    )
}

fn stmt(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, sp())
}

/// A `while (1) { <body> }`.
fn while_of(body: Vec<HirStmt>) -> HirStmt {
    stmt(HirStmtKind::While(HirWhileStmt {
        condition: lit(1),
        body: HirBlock::new(body, sp()),
        bounds_prechecks: Vec::new(),
        meta: HirLoopMeta::default(),
    }))
}

/// An `if (1) { <then> }` with no else arm.
fn if_of(then_block: Vec<HirStmt>) -> HirStmt {
    stmt(HirStmtKind::If(HirIfStmt {
        condition: lit(1),
        then_block: HirBlock::new(then_block, sp()),
        else_arm: None,
    }))
}

/// A statement that evaluates something and flows on.
fn expr_stmt() -> HirStmt {
    stmt(HirStmtKind::Expression(lit(0)))
}

/// Build `body` and hand back the walker, so a test can read the graph it
/// described.
fn build(body: Vec<HirStmt>) -> (Scan<'static>, Vec<Vec<usize>>) {
    // Leaked so the walker's borrowed stability sets outlive the call — the
    // sets are empty in every case here, since none of these bodies rebinds.
    static EMPTY_LOCALS: OnceLock<HashSet<LocalId>> = OnceLock::new();
    static EMPTY_PARAMS: OnceLock<HashSet<ParamId>> = OnceLock::new();
    let wl = EMPTY_LOCALS.get_or_init(HashSet::new);
    let wp = EMPTY_PARAMS.get_or_init(HashSet::new);
    let mut scan = Scan::new_build(wl, wp);
    let mut block = HirBlock::new(body, sp());
    scan.walk(&mut block);
    let preds = scan.preds().to_vec();
    (scan, preds)
}

/// The latch is the edge that makes a loop a loop. Without it the body reads as
/// straight-line code and every guard proven before the loop is taken as
/// holding on every iteration.
#[test]
fn test_scan_while_wires_the_latch_from_the_body_back_to_the_header() {
    let (scan, preds) = build(vec![while_of(vec![expr_stmt()])]);
    assert!(!scan.bailed());
    assert!(
        preds[0].iter().any(|&p| p > 0),
        "the loop header must have a predecessor from inside its own body"
    );
}

/// A `break` leaves with the guard still **true**, so its edge must reach the
/// exit join without passing through the node that assumes the guard false.
#[test]
fn test_scan_break_reaches_the_exit_join_and_not_the_guard_false_node() {
    let (scan, preds) = build(vec![while_of(vec![stmt(HirStmtKind::Break)])]);
    assert!(!scan.bailed());
    // header 0 → guard_false 1 → exit_join 2, and header 0 → guard_true 3.
    assert!(
        preds[2].contains(&3),
        "the break must reach the loop's exit join"
    );
    assert!(
        !preds[1].contains(&3),
        "the break must not inherit guard-false"
    );
}

/// A `continue` re-enters the loop, so it lands on the header — the same target
/// the latch has, which is what keeps the header the only widening point.
#[test]
fn test_scan_continue_reaches_the_loop_header() {
    let (scan, preds) = build(vec![while_of(vec![stmt(HirStmtKind::Continue)])]);
    assert!(!scan.bailed());
    assert!(
        preds[0].contains(&3),
        "the continue must reach the loop header"
    );
}

/// A statement after a `return` is not reached, so it gets no node. A node with
/// no predecessors reads as the function entry to every forward solver, and
/// giving unreachable code one asserts the entry facts on a path nothing takes.
#[test]
fn test_scan_code_after_a_return_mints_no_node() {
    let (scan, preds) = build(vec![stmt(HirStmtKind::Return(None)), expr_stmt()]);
    assert!(!scan.bailed());
    assert_eq!(preds.len(), 1, "unreachable code contributes no node");
}

/// An `if` with no `else` falls through from the condition, so the statement
/// after it has both the then-arm's tail and the condition as predecessors.
#[test]
fn test_scan_if_without_else_joins_the_then_arm_with_the_condition() {
    let (scan, preds) = build(vec![if_of(vec![expr_stmt()]), expr_stmt()]);
    assert!(!scan.bailed());
    // cond 0, then-arm 1, the statement after the if 2.
    assert_eq!(
        preds[2],
        vec![1, 0],
        "the join sees both fall-through paths"
    );
}

/// A jump the pass models must not disable it: bailing on one `continue`
/// anywhere would silence every elision in the function, including in loops the
/// scan never touched.
#[test]
fn test_scan_does_not_bail_on_a_jump_inside_its_loop() {
    for kind in [HirStmtKind::Continue, HirStmtKind::Break] {
        let (scan, _) = build(vec![while_of(vec![stmt(kind)])]);
        assert!(!scan.bailed(), "a jump the pass models must not disable it");
    }
}

/// A jump with no enclosing loop is malformed input: the builder has no target
/// to edge it at, and a jump wired nowhere is exactly the missing predecessor
/// this pass cannot survive.
#[test]
fn test_scan_bails_on_a_jump_outside_any_loop() {
    for kind in [HirStmtKind::Continue, HirStmtKind::Break] {
        let (scan, _) = build(vec![stmt(kind)]);
        assert!(scan.bailed(), "a jump with no loop to land in keeps guards");
    }
}

/// A construct whose control flow the pass genuinely does not model still
/// bails — the modelled set must stay narrow.
#[test]
fn test_scan_still_bails_on_an_unmodelled_statement() {
    let (scan, _) = build(vec![stmt(HirStmtKind::Throw(HirThrowStmt {
        value: lit(1),
        thrown_class: None,
        value_owned: false,
        withheld: Vec::new(),
    }))]);
    assert!(scan.bailed(), "an unmodelled statement keeps every guard");
}
