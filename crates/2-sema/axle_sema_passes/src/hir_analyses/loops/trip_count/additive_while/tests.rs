//! The additive `while` prover over hand-built loops, one refusal per twin of
//! an accepted shape. The end-to-end half lives in
//! `crates/2-sema/axle_sema/tests/pipeline/trip_count_additive_while.rs`, which reads
//! the stamp off a lowered program: a hand-built body only proves agreement with
//! this file's own model of where sema parks the step.

use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ops::{ArithOp, CompoundOp, IncDecOp};
use axle_hir_core::ty::ScalarSignedness;

use axle_common::Mutability;
use axle_hir::expr::{
    HirArithBinary, HirAssignExpr, HirCmpBinary, HirCompoundExpr, HirIncDecExpr, HirLValue,
};
use axle_hir::stmt::{HirIfStmt, HirVariableDecl};

use super::*;

/// The counter under test.
const COUNTER: LocalId = LocalId(0);

/// A local the loop reads and never steps.
const OTHER: LocalId = LocalId(1);

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

fn lit(n: i128) -> HirExpr {
    expr(HirType::I32, HirExprKind::IntLiteral(n))
}

fn local(id: LocalId) -> HirExpr {
    expr(HirType::I32, HirExprKind::Local(id))
}

fn compare(op: CmpOp, lhs: HirExpr, rhs: HirExpr, compare_ty: HirType) -> HirExpr {
    expr(
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: compare_ty,
            signedness: ScalarSignedness::default(),
        }),
    )
}

fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    arith(ArithOp::Add, lhs, rhs)
}

fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    expr(
        HirType::I32,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            exactness: Default::default(),
        }),
    )
}

fn assign(target: LocalId, value: HirExpr) -> HirExpr {
    expr(
        HirType::I32,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(target),
            value: Box::new(value),
        }),
    )
}

/// `counter = counter + by`.
fn step_by(by: i128) -> HirExpr {
    assign(COUNTER, add(local(COUNTER), lit(by)))
}

fn statement(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
}

fn declare(local: LocalId, init: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: "c".into(),
            ty: HirType::I32,
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        Span::dummy(),
    )
}

fn block(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, Span::dummy())
}

/// A block whose last expression is parked in `result`, which is where
/// lowering leaves the final statement of a body.
fn block_ending_with(mut stmts: Vec<HirStmt>, last: HirExpr) -> HirBlock {
    let mut b = HirBlock::new(Vec::new(), Span::dummy());
    b.stmts.append(&mut stmts);
    b.result = Some(Box::new(last));
    b
}

fn while_loop(condition: HirExpr, body: HirBlock) -> HirWhileStmt {
    HirWhileStmt {
        condition,
        body,
        bounds_prechecks: Vec::new(),
        meta: Default::default(),
    }
}

fn below(limit: i128) -> HirExpr {
    compare(CmpOp::Less, local(COUNTER), lit(limit), HirType::I32)
}

fn at_most(n: u32) -> HirTripCount {
    HirTripCount::AtMost(NonZeroU32::new(n).expect("the bound is non-zero"))
}

fn counter_tys(ty: HirType) -> HashMap<LocalId, HirType> {
    HashMap::from([(COUNTER, ty), (OTHER, HirType::I32)])
}

/// The bound of `w` after `before`, with nothing address-taken.
fn bound(w: &HirWhileStmt, before: &[HirStmt]) -> HirTripCount {
    bound_with(w, before, &AddressTaken::default(), HirType::I32)
}

fn bound_with(
    w: &HirWhileStmt,
    before: &[HirStmt],
    address_taken: &AddressTaken,
    counter_ty: HirType,
) -> HirTripCount {
    let local_tys = counter_tys(counter_ty);
    CounterFacts {
        local_tys: &local_tys,
        address_taken,
    }
    .while_trip_count(w, before)
}

fn from_zero() -> Vec<HirStmt> {
    vec![declare(COUNTER, lit(0))]
}

/// `while (c < 6000) { c = c + 1; … }` is entered at most 6000 times: the
/// `break` inside only shortens it.
#[test]
fn test_additive_while_literal_limit_bounds_the_loop_by_its_limit() {
    let body = block(vec![statement(step_by(1)), statement(lit(0))]);
    let w = while_loop(below(6000), body);
    assert_eq!(bound(&w, &from_zero()), at_most(6000));
}

/// The step as the block's tail, where lowering parks a body's last statement.
#[test]
fn test_additive_while_step_in_the_block_tail_is_found() {
    let w = while_loop(below(10), block_ending_with(Vec::new(), step_by(1)));
    assert_eq!(bound(&w, &from_zero()), at_most(10));
}

/// `c <= 6000` runs the body for `0..=6000`.
#[test]
fn test_additive_while_inclusive_limit_counts_the_endpoint() {
    let condition = compare(CmpOp::LessEq, local(COUNTER), lit(6000), HirType::I32);
    let w = while_loop(condition, block(vec![statement(step_by(1))]));
    assert_eq!(bound(&w, &from_zero()), at_most(6001));
}

/// `0, 2, 4, 6` pass `c < 7`: the bound is the ceiling of the span over the step.
#[test]
fn test_additive_while_step_of_two_rounds_the_span_up() {
    let w = while_loop(below(7), block(vec![statement(step_by(2))]));
    assert_eq!(bound(&w, &from_zero()), at_most(4));
}

/// `0, 2, 4, 6` all pass `c <= 6`: the endpoint and the stride compose, and the
/// bound is the ceil of a span that includes the endpoint.
#[test]
fn test_additive_while_inclusive_step_of_two_counts_the_endpoint() {
    let condition = compare(CmpOp::LessEq, local(COUNTER), lit(6), HirType::I32);
    let w = while_loop(condition, block(vec![statement(step_by(2))]));
    assert_eq!(bound(&w, &from_zero()), at_most(4));
}

/// The counter's start is what the declaration says, not zero.
#[test]
fn test_additive_while_start_value_shortens_the_span() {
    let w = while_loop(below(15), block(vec![statement(step_by(1))]));
    assert_eq!(bound(&w, &[declare(COUNTER, lit(10))]), at_most(5));
}

/// A loop that never enters its body still tests once.
#[test]
fn test_additive_while_start_past_the_limit_is_bounded_by_one() {
    let w = while_loop(below(3), block(vec![statement(step_by(1))]));
    assert_eq!(bound(&w, &[declare(COUNTER, lit(9))]), at_most(1));
}

/// `c += 3` and `c++` are steps too.
#[test]
fn test_additive_while_compound_and_increment_steps_are_recognised() {
    let compound = expr(
        HirType::I32,
        HirExprKind::Compound(HirCompoundExpr {
            op: CompoundOp::Arith(ArithOp::Add),
            target: HirLValue::Local(COUNTER),
            value: Box::new(lit(3)),
            exactness: Default::default(),
        }),
    );
    let w = while_loop(below(9), block(vec![statement(compound)]));
    assert_eq!(bound(&w, &from_zero()), at_most(3));

    let increment = expr(
        HirType::I32,
        HirExprKind::IncDec(HirIncDecExpr {
            target: HirLValue::Local(COUNTER),
            op: IncDecOp::PostInc,
            exactness: Default::default(),
        }),
    );
    let w = while_loop(below(9), block(vec![statement(increment)]));
    assert_eq!(bound(&w, &from_zero()), at_most(9));
}

/// Two steps double the stride the bound assumes.
#[test]
fn test_additive_while_two_steps_are_refused() {
    let body = block(vec![statement(step_by(1)), statement(step_by(1))]);
    let w = while_loop(below(100), body);
    assert_eq!(bound(&w, &from_zero()), HirTripCount::Unknown);
}

/// A step under an `if` does not run on every iteration.
#[test]
fn test_additive_while_conditional_step_is_refused() {
    let guarded = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
            then_block: block(vec![statement(step_by(1))]),
            else_arm: None,
        }),
        Span::dummy(),
    );
    let w = while_loop(below(100), block(vec![guarded]));
    assert_eq!(bound(&w, &from_zero()), HirTripCount::Unknown);
}

/// A second write elsewhere in the body may move the counter anywhere.
#[test]
fn test_additive_while_counter_written_elsewhere_is_refused() {
    let reset = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
            then_block: block(vec![statement(assign(COUNTER, lit(0)))]),
            else_arm: None,
        }),
        Span::dummy(),
    );
    let body = block(vec![statement(step_by(1)), reset]);
    let w = while_loop(below(100), body);
    assert_eq!(bound(&w, &from_zero()), HirTripCount::Unknown);
}

/// An address handed out lets a call write the counter unseen.
#[test]
fn test_additive_while_address_taken_counter_is_refused() {
    let mut address_taken = AddressTaken::default();
    address_taken.locals.insert(COUNTER);
    let w = while_loop(below(100), block(vec![statement(step_by(1))]));
    assert_eq!(
        bound_with(&w, &from_zero(), &address_taken, HirType::I32),
        HirTripCount::Unknown
    );
}

/// A limit that is a value has no bound to read.
#[test]
fn test_additive_while_non_literal_limit_is_refused() {
    let condition = compare(CmpOp::Less, local(COUNTER), local(OTHER), HirType::I32);
    let w = while_loop(condition, block(vec![statement(step_by(1))]));
    assert_eq!(bound(&w, &from_zero()), HirTripCount::Unknown);
}

/// A counter that starts at a value, or is not declared in the block, has no
/// start to count from.
#[test]
fn test_additive_while_start_that_is_not_a_literal_is_refused() {
    let w = while_loop(below(100), block(vec![statement(step_by(1))]));
    assert_eq!(
        bound(&w, &[declare(COUNTER, local(OTHER))]),
        HirTripCount::Unknown
    );
    assert_eq!(bound(&w, &[]), HirTripCount::Unknown);
}

/// A write between the declaration and the loop replaces the start.
#[test]
fn test_additive_while_write_between_declaration_and_loop_is_refused() {
    let before = vec![
        declare(COUNTER, lit(0)),
        statement(assign(COUNTER, lit(50))),
    ];
    let w = while_loop(below(100), block(vec![statement(step_by(1))]));
    assert_eq!(bound(&w, &before), HirTripCount::Unknown);
}

/// A counter that falls never reaches an upper limit.
#[test]
fn test_additive_while_negative_step_is_refused() {
    let down = assign(COUNTER, add(local(COUNTER), lit(-1)));
    let w = while_loop(below(100), block(vec![statement(down)]));
    assert_eq!(bound(&w, &from_zero()), HirTripCount::Unknown);

    let subtract = assign(COUNTER, arith(ArithOp::Sub, local(COUNTER), lit(1)));
    let w = while_loop(below(100), block(vec![statement(subtract)]));
    assert_eq!(bound(&w, &from_zero()), HirTripCount::Unknown);
}

/// A step of zero never moves the counter.
#[test]
fn test_additive_while_zero_step_is_refused() {
    let w = while_loop(below(100), block(vec![statement(step_by(0))]));
    assert_eq!(bound(&w, &from_zero()), HirTripCount::Unknown);
}

/// A `continue` skips the step, so the counter can stand still.
#[test]
fn test_additive_while_continue_before_the_step_is_refused() {
    let skip = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
            then_block: block(vec![HirStmt::new(HirStmtKind::Continue, Span::dummy())]),
            else_arm: None,
        }),
        Span::dummy(),
    );
    let body = block(vec![skip, statement(step_by(1))]);
    let w = while_loop(below(100), body);
    assert_eq!(bound(&w, &from_zero()), HirTripCount::Unknown);
}

/// A `break` only shortens the loop, so the bound stands.
#[test]
fn test_additive_while_break_keeps_the_bound() {
    let leave = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
            then_block: block(vec![HirStmt::new(HirStmtKind::Break, Span::dummy())]),
            else_arm: None,
        }),
        Span::dummy(),
    );
    let body = block(vec![statement(step_by(1)), leave]);
    let w = while_loop(below(100), body);
    assert_eq!(bound(&w, &from_zero()), at_most(100));
}

/// The step after the last test must stay inside the type: an `i8` counter
/// stepped past 127 would wrap below the limit.
#[test]
fn test_additive_while_step_that_can_wrap_the_counter_is_refused() {
    let condition = compare(CmpOp::LessEq, local(COUNTER), lit(127), HirType::I8);
    let w = while_loop(condition, block(vec![statement(step_by(1))]));
    assert_eq!(
        bound_with(&w, &from_zero(), &AddressTaken::default(), HirType::I8),
        HirTripCount::Unknown
    );

    let condition = compare(CmpOp::Less, local(COUNTER), lit(127), HirType::I8);
    let w = while_loop(condition, block(vec![statement(step_by(1))]));
    assert_eq!(
        bound_with(&w, &from_zero(), &AddressTaken::default(), HirType::I8),
        at_most(127)
    );
}

/// A comparison made in a wider type than the counter's names a limit the
/// counter's own arithmetic does not share.
#[test]
fn test_additive_while_comparison_in_another_width_is_refused() {
    let condition = compare(CmpOp::Less, local(COUNTER), lit(100), HirType::I64);
    let w = while_loop(condition, block(vec![statement(step_by(1))]));
    assert_eq!(bound(&w, &from_zero()), HirTripCount::Unknown);
}

/// A limit outside the counter's type cannot be a bound on it.
#[test]
fn test_additive_while_limit_outside_the_type_is_refused() {
    let condition = compare(CmpOp::Less, local(COUNTER), lit(300), HirType::I8);
    let w = while_loop(condition, block(vec![statement(step_by(1))]));
    assert_eq!(
        bound_with(&w, &from_zero(), &AddressTaken::default(), HirType::I8),
        HirTripCount::Unknown
    );
}
