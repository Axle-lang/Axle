//! Tests for `HirArithBinary::division_in`: the operator of a division at the top of
//! an expression, and nothing nested under another operator.

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ops::ArithOp;
use axle_hir_core::ty::HirType;

use crate::expr::{HirArithBinary, HirExpr, HirExprKind};

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
}

fn local(id: u32) -> HirExpr {
    expr(HirExprKind::Local(LocalId::new(id)))
}

fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    expr(HirExprKind::ArithBinary(HirArithBinary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
        unified_ty: HirType::I64,
        div: Default::default(),
        signedness: Default::default(),
        exactness: Default::default(),
    }))
}

#[test]
fn test_division_in_a_quotient_is_the_operator() {
    let mut value = arith(ArithOp::Div, local(1), local(2));
    let operation = HirArithBinary::division_in(&mut value).expect("a quotient divides");
    assert!(matches!(operation.op, ArithOp::Div));
}

#[test]
fn test_division_in_a_remainder_is_the_operator() {
    let mut value = arith(ArithOp::Mod, local(1), local(2));
    assert!(HirArithBinary::division_in(&mut value).is_some());
}

#[test]
fn test_division_in_a_sum_product_or_difference_is_none() {
    for op in [ArithOp::Add, ArithOp::Sub, ArithOp::Mul] {
        let mut value = arith(op, local(1), local(2));
        assert!(HirArithBinary::division_in(&mut value).is_none(), "{op:?}");
    }
}

/// A division under a sum is not the top operator, so it is not this one.
#[test]
fn test_division_in_a_division_under_a_sum_is_none() {
    let quotient = arith(ArithOp::Div, local(1), local(2));
    let mut value = arith(ArithOp::Add, quotient, local(3));
    assert!(HirArithBinary::division_in(&mut value).is_none());
}

#[test]
fn test_division_in_a_division_on_the_right_of_a_sum_is_none() {
    let quotient = arith(ArithOp::Mod, local(1), local(2));
    let mut value = arith(ArithOp::Sub, local(3), quotient);
    assert!(HirArithBinary::division_in(&mut value).is_none());
}

#[test]
fn test_division_in_a_plain_local_is_none() {
    let mut value = local(1);
    assert!(HirArithBinary::division_in(&mut value).is_none());
}

/// The answer is a mutable view of the operation, so a pass can stamp it in place.
#[test]
fn test_division_in_hands_out_the_operation_the_expression_holds() {
    let mut value = arith(ArithOp::Div, local(1), local(2));
    if let Some(operation) = HirArithBinary::division_in(&mut value) {
        operation.unified_ty = HirType::I32;
    }
    let HirExprKind::ArithBinary(operation) = &value.kind else {
        panic!("the expression stays an operator");
    };
    assert_eq!(operation.unified_ty, HirType::I32);
}
