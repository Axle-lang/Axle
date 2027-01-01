//! Tests for `HirStmt::can_leave_the_function`: a statement that is, or holds at any
//! depth, a `return` or a `throw` leaves the function; a `break` leaves a loop only.

use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind};
use crate::stmt::{HirBlock, HirStmt, HirStmtKind, HirThrowStmt};

fn int(value: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(value),
    )
}

fn stmt(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, Span::dummy())
}

fn nested(stmts: Vec<HirStmt>) -> HirStmt {
    stmt(HirStmtKind::Block(HirBlock::new(stmts, Span::dummy())))
}

#[test]
fn test_can_leave_the_function_a_bare_return_leaves_it() {
    assert!(stmt(HirStmtKind::Return(None)).can_leave_the_function());
}

#[test]
fn test_can_leave_the_function_a_throw_leaves_it() {
    let thrown = stmt(HirStmtKind::Throw(HirThrowStmt {
        value: int(1),
        thrown_class: None,
        value_owned: false,
        withheld: Vec::new(),
    }));
    assert!(thrown.can_leave_the_function());
}

#[test]
fn test_can_leave_the_function_a_return_inside_a_nested_block_leaves_it() {
    let inner = stmt(HirStmtKind::Return(Some(int(2))));
    assert!(nested(vec![inner]).can_leave_the_function());
}

#[test]
fn test_can_leave_the_function_a_return_two_blocks_down_leaves_it() {
    let deepest = stmt(HirStmtKind::Return(None));
    assert!(nested(vec![nested(vec![deepest])]).can_leave_the_function());
}

#[test]
fn test_can_leave_the_function_a_lone_expression_does_not_leave_it() {
    assert!(!stmt(HirStmtKind::Expression(int(3))).can_leave_the_function());
}

#[test]
fn test_can_leave_the_function_an_empty_block_does_not_leave_it() {
    assert!(!nested(Vec::new()).can_leave_the_function());
}

/// A `break` leaves a loop, not the function.
#[test]
fn test_can_leave_the_function_a_break_does_not_leave_it() {
    assert!(!stmt(HirStmtKind::Break).can_leave_the_function());
}
