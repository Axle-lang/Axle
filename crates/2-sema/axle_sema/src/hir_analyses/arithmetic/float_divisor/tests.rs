//! Hand-built bodies for the float-divisor proof: each test names the shape that
//! must drop the guard and its closest neighbour that must keep it, so a rule
//! widened past its argument turns a `Checked` assertion red.
//!
//! Local ids: `0` is the divisor `d`, `1` the dividend `x`, `2` an integer `n`,
//! `3` a constant holder `t`.

use std::sync::atomic::{AtomicU32, Ordering};

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    ArithOp, CastKind, CmpOp, DivGuard, HirArithBinary, HirAssignExpr, HirBlock, HirCastExpr,
    HirCmpBinary, HirConditional, HirElse, HirExpr, HirExprKind, HirFunction, HirIfStmt, HirLValue,
    HirLogicBinary, HirLoopMeta, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType,
    HirUnaryExpr, HirVariableDecl, HirWhileStmt, LocalId, LogicOp, UnaryOp,
};

use super::run;

/// Node id of the division under test.
const DIVISION: u32 = 100;

static NEXT_FILLER_ID: AtomicU32 = AtomicU32::new(1000);

fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
    let id = NEXT_FILLER_ID.fetch_add(1, Ordering::Relaxed);
    HirExpr::new(HirNodeId::new(id), Span::dummy(), ty, kind)
}

fn float(value: f64) -> HirExpr {
    node(HirType::F64, HirExprKind::FloatLiteral(value))
}

fn negated(operand: HirExpr) -> HirExpr {
    node(
        HirType::F64,
        HirExprKind::Unary(HirUnaryExpr {
            op: UnaryOp::Neg,
            operand: Box::new(operand),
        }),
    )
}

fn int(value: i128) -> HirExpr {
    node(HirType::I64, HirExprKind::IntLiteral(value))
}

fn float_local(id: u32) -> HirExpr {
    node(HirType::F64, HirExprKind::Local(LocalId::new(id)))
}

fn int_local(id: u32) -> HirExpr {
    node(HirType::I64, HirExprKind::Local(LocalId::new(id)))
}

fn to_float(operand: HirExpr) -> HirExpr {
    node(
        HirType::F64,
        HirExprKind::Cast(HirCastExpr {
            expr: Box::new(operand),
            to: HirType::F64,
            kind: CastKind::IntToFloat,
            narrowing_fit: Default::default(),
            signedness: Default::default(),
        }),
    )
}

fn arith(op: ArithOp, ty: HirType, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    node(
        ty.clone(),
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: ty,
            signedness: Default::default(),
            exactness: Default::default(),
        }),
    )
}

/// `lhs / rhs` at the id the assertions look up.
fn division_of(ty: HirType, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    let mut expr = arith(ArithOp::Div, ty, lhs, rhs);
    expr.id = HirNodeId::new(DIVISION);
    expr
}

fn division(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    division_of(HirType::F64, lhs, rhs)
}

fn compare(op: CmpOp, lhs: HirExpr, rhs: HirExpr, unified: HirType) -> HirExpr {
    node(
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: unified,
            signedness: Default::default(),
        }),
    )
}

/// `d <op> constant` over `f64`.
fn test_d(op: CmpOp, constant: HirExpr) -> HirExpr {
    compare(op, float_local(0), constant, HirType::F64)
}

fn opaque_condition() -> HirExpr {
    node(HirType::Bool, HirExprKind::BoolLiteral(true))
}

fn stmt(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, Span::dummy())
}

fn block(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, Span::dummy())
}

fn returning(value: HirExpr) -> HirStmt {
    stmt(HirStmtKind::Return(Some(value)))
}

fn evaluate(value: HirExpr) -> HirStmt {
    stmt(HirStmtKind::Expression(value))
}

fn branch(cond: HirExpr, then: Vec<HirStmt>, otherwise: Option<Vec<HirStmt>>) -> HirStmt {
    stmt(HirStmtKind::If(HirIfStmt {
        condition: cond,
        then_block: block(then),
        else_arm: otherwise.map(|stmts| HirElse::Block(block(stmts))),
    }))
}

fn store(local: u32, value: HirExpr) -> HirStmt {
    evaluate(node(
        HirType::F64,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(local)),
            value: Box::new(value),
        }),
    ))
}

fn declare(local: u32, init: HirExpr) -> HirStmt {
    stmt(HirStmtKind::VariableDecl(HirVariableDecl {
        local: LocalId::new(local),
        name: "v".into(),
        ty: HirType::F64,
        init: Some(init),
        mutability: Mutability::Mutable,
    }))
}

fn looping(body: Vec<HirStmt>) -> HirStmt {
    stmt(HirStmtKind::While(HirWhileStmt {
        condition: opaque_condition(),
        body: block(body),
        bounds_prechecks: Vec::new(),
        meta: HirLoopMeta::default(),
    }))
}

/// The plan the division under test carries after the pass ran over `stmts`.
fn guard_after(stmts: Vec<HirStmt>) -> DivGuard {
    let function = HirFunction {
        name: "f".into(),
        body: block(stmts),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut program = HirProgram::new();
    program.push_function(function);
    run(&mut program);
    division_guard(&program)
}

fn division_guard(program: &HirProgram) -> DivGuard {
    struct DivGuardFinder(Option<DivGuard>);
    impl HirVisit for DivGuardFinder {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::ArithBinary(arith) = &expr.kind {
                if expr.id == HirNodeId::new(DIVISION) {
                    self.0 = Some(*arith.div_facts().guard);
                }
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut finder = DivGuardFinder(None);
    finder.visit_block(&program.functions[0].body);
    finder.0.expect("the fixture holds the division under test")
}

const PROVEN: DivGuard = DivGuard::ProvenPositiveDivisor;
const KEPT: DivGuard = DivGuard::Checked;

fn x_over_d() -> HirExpr {
    division(float_local(1), float_local(0))
}

#[test]
fn test_float_divisor_nonzero_literal_is_stamped() {
    assert_eq!(
        guard_after(vec![returning(division(float(1.0), float(2.0)))]),
        PROVEN
    );
}

#[test]
fn test_float_divisor_zero_literal_keeps_the_guard() {
    assert_eq!(
        guard_after(vec![returning(division(float(1.0), float(0.0)))]),
        KEPT
    );
}

#[test]
fn test_float_divisor_f32_literal_that_flushes_to_zero_keeps_the_guard() {
    let tiny = node(HirType::F32, HirExprKind::FloatLiteral(1e-50));
    let one = node(HirType::F32, HirExprKind::FloatLiteral(1.0));
    let tiny_division = division_of(HirType::F32, one, tiny);
    assert_eq!(guard_after(vec![returning(tiny_division)]), KEPT);
}

#[test]
fn test_float_divisor_unknown_local_keeps_the_guard() {
    assert_eq!(guard_after(vec![returning(x_over_d())]), KEPT);
}

#[test]
fn test_float_divisor_integer_division_is_left_to_the_integer_passes() {
    let integer = division_of(HirType::I64, int(7), int(2));
    assert_eq!(guard_after(vec![returning(integer)]), KEPT);
}

#[test]
fn test_float_divisor_dominating_greater_than_zero_is_stamped() {
    let body = branch(
        test_d(CmpOp::Greater, float(0.0)),
        vec![returning(x_over_d())],
        None,
    );
    assert_eq!(guard_after(vec![body]), PROVEN);
}

#[test]
fn test_float_divisor_else_of_greater_than_zero_keeps_the_guard() {
    let body = branch(
        test_d(CmpOp::Greater, float(0.0)),
        vec![],
        Some(vec![returning(x_over_d())]),
    );
    assert_eq!(guard_after(vec![body]), KEPT);
}

#[test]
fn test_float_divisor_else_of_less_equal_zero_is_stamped() {
    // `d <= 0.0` failed: `d` is positive or NaN, and neither is a zero divisor.
    let body = branch(
        test_d(CmpOp::LessEq, float(0.0)),
        vec![],
        Some(vec![returning(x_over_d())]),
    );
    assert_eq!(guard_after(vec![body]), PROVEN);
}

#[test]
fn test_float_divisor_greater_equal_zero_keeps_the_guard() {
    let body = branch(
        test_d(CmpOp::GreaterEq, float(0.0)),
        vec![returning(x_over_d())],
        None,
    );
    assert_eq!(guard_after(vec![body]), KEPT);
}

#[test]
fn test_float_divisor_greater_equal_positive_constant_is_stamped() {
    let body = branch(
        test_d(CmpOp::GreaterEq, float(1.0)),
        vec![returning(x_over_d())],
        None,
    );
    assert_eq!(guard_after(vec![body]), PROVEN);
}

#[test]
fn test_float_divisor_less_than_negative_literal_is_stamped() {
    let body = branch(
        test_d(CmpOp::Less, negated(float(1.0))),
        vec![returning(x_over_d())],
        None,
    );
    assert_eq!(guard_after(vec![body]), PROVEN);
}

#[test]
fn test_float_divisor_swapped_operands_read_the_opposite_order() {
    let cond = compare(CmpOp::Less, float(0.0), float_local(0), HirType::F64);
    let body = branch(cond, vec![returning(x_over_d())], None);
    assert_eq!(guard_after(vec![body]), PROVEN);
}

#[test]
fn test_float_divisor_threshold_held_in_a_constant_local_is_stamped() {
    let threshold = declare(3, float(0.5));
    let cond = compare(CmpOp::Greater, float_local(0), float_local(3), HirType::F64);
    let body = branch(cond, vec![returning(x_over_d())], None);
    assert_eq!(guard_after(vec![threshold, body]), PROVEN);
}

#[test]
fn test_float_divisor_negative_threshold_keeps_the_guard() {
    let threshold = declare(3, negated(float(0.5)));
    let cond = compare(CmpOp::Greater, float_local(0), float_local(3), HirType::F64);
    let body = branch(cond, vec![returning(x_over_d())], None);
    assert_eq!(guard_after(vec![threshold, body]), KEPT);
}

#[test]
fn test_float_divisor_early_exit_on_zero_is_stamped() {
    let guard = branch(
        test_d(CmpOp::Eq, float(0.0)),
        vec![returning(float(0.0))],
        None,
    );
    assert_eq!(guard_after(vec![guard, returning(x_over_d())]), PROVEN);
}

#[test]
fn test_float_divisor_zero_test_that_falls_through_keeps_the_guard() {
    let guard = branch(
        test_d(CmpOp::Eq, float(0.0)),
        vec![evaluate(float(0.0))],
        None,
    );
    assert_eq!(guard_after(vec![guard, returning(x_over_d())]), KEPT);
}

#[test]
fn test_float_divisor_reassigned_after_the_test_keeps_the_guard() {
    let body = branch(
        test_d(CmpOp::Greater, float(0.0)),
        vec![store(0, float(0.0)), returning(x_over_d())],
        None,
    );
    assert_eq!(guard_after(vec![body]), KEPT);
}

#[test]
fn test_float_divisor_assigned_a_nonzero_literal_is_stamped() {
    assert_eq!(
        guard_after(vec![store(0, float(2.0)), returning(x_over_d())]),
        PROVEN
    );
}

#[test]
fn test_float_divisor_write_on_one_path_loses_the_fact_at_the_merge() {
    let conditional_reset = branch(opaque_condition(), vec![store(0, float(0.0))], None);
    let body = branch(
        test_d(CmpOp::Greater, float(0.0)),
        vec![conditional_reset, returning(x_over_d())],
        None,
    );
    assert_eq!(guard_after(vec![body]), KEPT);
}

#[test]
fn test_float_divisor_loop_that_rewrites_the_divisor_keeps_the_guard() {
    let body = branch(
        test_d(CmpOp::Greater, float(0.0)),
        vec![looping(vec![
            evaluate(x_over_d()),
            store(0, float_local(1)),
        ])],
        None,
    );
    assert_eq!(guard_after(vec![body]), KEPT);
}

#[test]
fn test_float_divisor_loop_that_leaves_the_divisor_alone_is_stamped() {
    let body = branch(
        test_d(CmpOp::Greater, float(0.0)),
        vec![looping(vec![evaluate(x_over_d())])],
        None,
    );
    assert_eq!(guard_after(vec![body]), PROVEN);
}

#[test]
fn test_float_divisor_address_taken_binding_keeps_the_guard() {
    let alias = evaluate(node(
        HirType::Unit,
        HirExprKind::AddrOf(Box::new(float_local(0))),
    ));
    let body = branch(
        test_d(CmpOp::Greater, float(0.0)),
        vec![returning(x_over_d())],
        None,
    );
    assert_eq!(guard_after(vec![alias, body]), KEPT);
}

#[test]
fn test_float_divisor_right_side_of_and_sees_the_left_test() {
    let inner = compare(CmpOp::Greater, x_over_d(), float(1.0), HirType::F64);
    let cond = node(
        HirType::Bool,
        HirExprKind::LogicBinary(HirLogicBinary {
            op: LogicOp::And,
            lhs: Box::new(test_d(CmpOp::Greater, float(0.0))),
            rhs: Box::new(inner),
        }),
    );
    assert_eq!(guard_after(vec![branch(cond, vec![], None)]), PROVEN);
}

#[test]
fn test_float_divisor_right_side_of_or_does_not_see_a_true_left_test() {
    let inner = compare(CmpOp::Greater, x_over_d(), float(1.0), HirType::F64);
    let cond = node(
        HirType::Bool,
        HirExprKind::LogicBinary(HirLogicBinary {
            op: LogicOp::Or,
            lhs: Box::new(test_d(CmpOp::Greater, float(0.0))),
            rhs: Box::new(inner),
        }),
    );
    assert_eq!(guard_after(vec![branch(cond, vec![], None)]), KEPT);
}

#[test]
fn test_float_divisor_ternary_arm_sees_its_condition() {
    let value = node(
        HirType::F64,
        HirExprKind::Ternary(HirConditional {
            cond: Box::new(test_d(CmpOp::NotEq, float(0.0))),
            then_expr: Box::new(x_over_d()),
            else_expr: Box::new(float(0.0)),
        }),
    );
    assert_eq!(guard_after(vec![returning(value)]), PROVEN);
}

#[test]
fn test_float_divisor_cast_of_a_guarded_integer_is_stamped() {
    let cond = compare(CmpOp::Greater, int_local(2), int(0), HirType::I64);
    let divide = division(float_local(1), to_float(int_local(2)));
    let body = branch(cond, vec![returning(divide)], None);
    assert_eq!(guard_after(vec![body]), PROVEN);
}

#[test]
fn test_float_divisor_cast_of_an_unguarded_integer_keeps_the_guard() {
    let divide = division(float_local(1), to_float(int_local(2)));
    assert_eq!(guard_after(vec![returning(divide)]), KEPT);
}

#[test]
fn test_float_divisor_square_plus_positive_constant_is_stamped() {
    let square = arith(ArithOp::Mul, HirType::F64, float_local(1), float_local(1));
    let sum = arith(ArithOp::Add, HirType::F64, square, float(1.0));
    assert_eq!(
        guard_after(vec![returning(division(float_local(4), sum))]),
        PROVEN
    );
}

#[test]
fn test_float_divisor_sum_of_two_squares_keeps_the_guard() {
    let first = arith(ArithOp::Mul, HirType::F64, float_local(1), float_local(1));
    let second = arith(ArithOp::Mul, HirType::F64, float_local(4), float_local(4));
    let sum = arith(ArithOp::Add, HirType::F64, first, second);
    assert_eq!(
        guard_after(vec![returning(division(float_local(5), sum))]),
        KEPT
    );
}

#[test]
fn test_float_divisor_product_of_nonzero_literals_keeps_the_guard() {
    // A product of non-zero floats can underflow to zero.
    let product = arith(ArithOp::Mul, HirType::F64, float(2.0), float(3.0));
    assert_eq!(
        guard_after(vec![returning(division(float_local(1), product))]),
        KEPT
    );
}

#[test]
fn test_float_divisor_product_of_two_different_values_is_not_non_negative() {
    let product = arith(ArithOp::Mul, HirType::F64, float_local(1), float_local(4));
    let sum = arith(ArithOp::Add, HirType::F64, product, float(1.0));
    assert_eq!(
        guard_after(vec![returning(division(float_local(5), sum))]),
        KEPT
    );
}
