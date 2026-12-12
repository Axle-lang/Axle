//! Each of the three refusals of the boost gate, and the body that passes all three.

use axle_common::limits::RANDOM_ACCESS_BOOST_BODY_COST_MAX;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::ops::ArithOp;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{
    CallEffect, HirArithBinary, HirCallExpr, HirCallTarget, HirExpr, HirExprKind,
};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirWhileStmt};

use super::body_earns_boost;

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
}

fn statement(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
}

fn block_of(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, Span::dummy())
}

fn empty_loop() -> HirStmt {
    HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: expr(HirExprKind::BoolLiteral(true)),
            body: block_of(Vec::new()),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        Span::dummy(),
    )
}

fn call_to(target: HirCallTarget) -> HirExpr {
    expr(HirExprKind::Call(HirCallExpr {
        target,
        args: Vec::new(),
        callee_span: Span::dummy(),
        effect: CallEffect::default(),
    }))
}

#[test]
fn test_body_earns_boost_small_call_free_body_is_true() {
    let body = block_of(vec![statement(expr(HirExprKind::IntLiteral(1)))]);
    assert!(body_earns_boost(&body));
}

#[test]
fn test_body_earns_boost_body_over_the_cost_bound_is_false() {
    let stmts = (0..=RANDOM_ACCESS_BOOST_BODY_COST_MAX)
        .map(|_| statement(expr(HirExprKind::IntLiteral(1))))
        .collect();
    assert!(!body_earns_boost(&block_of(stmts)));
}

#[test]
fn test_body_earns_boost_body_holding_a_call_is_false() {
    let target = HirCallTarget::Function(FunctionId::new(0));
    let body = block_of(vec![statement(call_to(target))]);
    assert!(!body_earns_boost(&body));
}

/// The boost belongs to the innermost loop: a body that holds a loop is
/// refused however small it is.
#[test]
fn test_body_earns_boost_body_holding_a_loop_is_false() {
    assert!(!body_earns_boost(&block_of(vec![empty_loop()])));
}

/// A loop nested under a branch is still an inner loop.
#[test]
fn test_body_earns_boost_loop_under_a_block_is_false() {
    let wrapped = HirStmt::new(
        HirStmtKind::Block(block_of(vec![empty_loop()])),
        Span::dummy(),
    );
    assert!(!body_earns_boost(&block_of(vec![wrapped])));
}

/// A call under an operand is still a call: the walk reaches every child, so
/// the verdict does not depend on the call sitting at statement level.
#[test]
fn test_body_earns_boost_call_nested_in_an_operand_is_false() {
    let call = call_to(HirCallTarget::Function(FunctionId::new(0)));
    let sum = expr(HirExprKind::ArithBinary(HirArithBinary {
        div: Default::default(),
        op: ArithOp::Add,
        lhs: Box::new(call),
        rhs: Box::new(expr(HirExprKind::IntLiteral(1))),
        unified_ty: HirType::I64,
        signedness: Default::default(),
        exactness: Default::default(),
    }));
    assert!(!body_earns_boost(&block_of(vec![statement(sum)])));
}

/// The bound is inclusive. Each statement here costs two (the statement and
/// its expression), so half the bound in statements lands exactly on it.
#[test]
fn test_body_earns_boost_body_at_exactly_the_cost_bound_is_true() {
    assert_eq!(
        RANDOM_ACCESS_BOOST_BODY_COST_MAX % 2,
        0,
        "the fixture needs an even cost bound"
    );
    let statement_count = (RANDOM_ACCESS_BOOST_BODY_COST_MAX / 2) as usize;
    let stmts = (0..statement_count)
        .map(|_| statement(expr(HirExprKind::IntLiteral(1))))
        .collect();
    assert!(body_earns_boost(&block_of(stmts)));
}

#[test]
fn test_body_earns_boost_vector_builtin_is_not_a_call() {
    use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};
    let target = HirCallTarget::VectorBuiltin {
        shape: VectorShape::new(VectorElem::F32, 4),
        op: VectorOp::Store,
    };
    let body = block_of(vec![statement(call_to(target))]);
    assert!(body_earns_boost(&body));
}
