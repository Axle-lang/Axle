//! The shapes the walk describes to the kernel builder, read back through the
//! predecessor lists and exits the builder produced.
//!
//! Each asserts an *edge*, because an edge is what the walk is responsible for.
//! In a must-analysis a missing predecessor is a missing `meet`, which makes the
//! state at that node *more precise* and so proves more — the direction of the
//! error is toward eliding a check nothing bounds.

use axle_diagnostics::Span;
use axle_hir::{
    HirDoWhileStmt, HirExpr, HirExprKind, HirIfStmt, HirLoopMeta, HirNodeId, HirStmt, HirStmtKind,
    HirType, HirWhileStmt,
};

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

fn expr_stmt() -> HirStmt {
    stmt(HirStmtKind::Expression(lit(0)))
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

/// Build `body` with no size context and hand back the walker.
fn build(body: Vec<HirStmt>) -> Cfg<'static> {
    let mut cfg = Cfg::new_build(None);
    let mut block = HirBlock::new(body, sp());
    cfg.walk(&mut block);
    cfg
}

/// The latch is what makes a loop a loop: without it `back_edge_targets` never
/// sees the header, nothing widens there, and the bound established before the
/// loop is read as holding on every iteration.
#[test]
fn test_cfg_while_wires_the_latch_from_the_body_back_to_the_header() {
    let cfg = build(vec![while_of(vec![expr_stmt()])]);
    assert!(!cfg.bailed());
    assert!(
        cfg.preds()[0].iter().any(|&p| p > 0),
        "the loop header must have a predecessor from inside its own body"
    );
}

/// A `break` leaves with the guard still **true**, so its edge reaches the exit
/// join without passing the node that assumes the guard false. Landing on that
/// node instead would carry `¬c` on a path where `c` held.
#[test]
fn test_cfg_break_reaches_the_exit_join_and_not_the_guard_false_node() {
    let cfg = build(vec![while_of(vec![stmt(HirStmtKind::Break)])]);
    assert!(!cfg.bailed());
    // header 0 → guard_false 1 → exit_join 2, and header 0 → guard_true 3.
    let preds = cfg.preds();
    assert!(preds[2].contains(&3), "the break reaches the exit join");
    assert!(
        !preds[1].contains(&3),
        "the break must not inherit guard-false"
    );
}

/// A `continue` re-enters the loop at its header, which is where the latch also
/// lands — so the header stays the single widening point of the loop.
#[test]
fn test_cfg_continue_reaches_the_loop_header() {
    let cfg = build(vec![while_of(vec![stmt(HirStmtKind::Continue)])]);
    assert!(!cfg.bailed());
    assert!(
        cfg.preds()[0].contains(&3),
        "the continue reaches the header"
    );
}

/// A statement after a `return` is not reached, so no node is minted for it. A
/// node with no predecessors is read as the function entry by the forward
/// solver, so giving unreachable code one asserts the entry's facts on a path
/// no execution takes — and then proves index bounds from them.
#[test]
fn test_cfg_code_after_a_return_mints_no_node() {
    let cfg = build(vec![stmt(HirStmtKind::Return(None)), expr_stmt()]);
    assert!(!cfg.bailed());
    assert_eq!(cfg.preds().len(), 1, "unreachable code contributes no node");
    assert_eq!(cfg.exits(), &[0], "the return is the function's only exit");
}

/// An `if` with no `else` falls through on the guard-false assumption, so the
/// statement after it joins the then-arm's tail with that assume-node — the
/// negation is carried, not discarded.
#[test]
fn test_cfg_if_without_else_joins_the_then_arm_with_the_guard_false_assume() {
    let cfg = build(vec![if_of(vec![expr_stmt()]), expr_stmt()]);
    assert!(!cfg.bailed());
    // cond 0, assume-true 1, then-arm 2, assume-false 3, the statement after 4.
    assert_eq!(
        cfg.preds()[4],
        vec![2, 3],
        "the join sees the then-arm and the guard-false fall-through"
    );
}

/// A `break` with no enclosing loop has no target. Wiring nothing would silently
/// drop the edge, so the builder refuses and the function bails.
#[test]
fn test_cfg_jump_outside_any_loop_bails() {
    for kind in [HirStmtKind::Break, HirStmtKind::Continue] {
        let cfg = build(vec![stmt(kind)]);
        assert!(cfg.bailed(), "a jump with no loop to land in keeps checks");
    }
}

/// A construct whose control flow the pass does not model still bails — the
/// modelled set must stay narrow.
#[test]
fn test_cfg_still_bails_on_an_unmodelled_loop() {
    let cfg = build(vec![stmt(HirStmtKind::DoWhile(HirDoWhileStmt {
        body: HirBlock::empty(sp()),
        condition: lit(1),
        meta: HirLoopMeta::default(),
    }))]);
    assert!(cfg.bailed(), "an unmodelled construct keeps every check");
}
