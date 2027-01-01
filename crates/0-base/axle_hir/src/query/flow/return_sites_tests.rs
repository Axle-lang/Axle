//! Tests for `HirBlock::sole_returned_value`: a body whose whole content is one value,
//! given as its result or as one `return`, and nothing else beside it.

use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind};
use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

const RESULT: i128 = 10;
const RETURNED: i128 = 20;
const OTHER: i128 = 30;

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
}

fn int(value: i128) -> HirExpr {
    expr(HirExprKind::IntLiteral(value))
}

fn returning(value: Option<HirExpr>) -> HirStmt {
    HirStmt::new(HirStmtKind::Return(value), Span::dummy())
}

fn evaluating(value: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(value), Span::dummy())
}

fn is_int(found: Option<&HirExpr>, value: i128) -> bool {
    let Some(expr) = found else {
        return false;
    };
    matches!(expr.kind, HirExprKind::IntLiteral(literal) if literal == value)
}

#[test]
fn test_sole_returned_value_a_block_of_only_a_result_gives_the_result() {
    let block = HirBlock::with_result(Vec::new(), int(RESULT), Span::dummy());
    assert!(is_int(block.sole_returned_value(), RESULT));
}

#[test]
fn test_sole_returned_value_a_block_of_only_a_return_gives_the_returned_value() {
    let block = HirBlock::new(vec![returning(Some(int(RETURNED)))], Span::dummy());
    assert!(is_int(block.sole_returned_value(), RETURNED));
}

#[test]
fn test_sole_returned_value_an_empty_block_is_none() {
    let block = HirBlock::new(Vec::new(), Span::dummy());
    assert!(block.sole_returned_value().is_none());
}

/// A bare `return;` returns no value, so there is none to hand on.
#[test]
fn test_sole_returned_value_a_lone_bare_return_is_none() {
    let block = HirBlock::new(vec![returning(None)], Span::dummy());
    assert!(block.sole_returned_value().is_none());
}

/// A return beside a result is two exits, not the one value this asks for.
#[test]
fn test_sole_returned_value_a_return_beside_a_result_is_none() {
    let mut block = HirBlock::new(vec![returning(Some(int(RETURNED)))], Span::dummy());
    block.result = Some(Box::new(int(RESULT)));
    assert!(block.sole_returned_value().is_none());
}

#[test]
fn test_sole_returned_value_a_return_beside_another_statement_is_none() {
    let block = HirBlock::new(
        vec![evaluating(int(OTHER)), returning(Some(int(RETURNED)))],
        Span::dummy(),
    );
    assert!(block.sole_returned_value().is_none());
}

#[test]
fn test_sole_returned_value_two_returns_are_none() {
    let block = HirBlock::new(
        vec![returning(Some(int(RETURNED))), returning(Some(int(OTHER)))],
        Span::dummy(),
    );
    assert!(block.sole_returned_value().is_none());
}

/// An expression statement is evaluated and dropped: it is no value handed on.
#[test]
fn test_sole_returned_value_a_lone_expression_statement_is_none() {
    let block = HirBlock::new(vec![evaluating(int(OTHER))], Span::dummy());
    assert!(block.sole_returned_value().is_none());
}
