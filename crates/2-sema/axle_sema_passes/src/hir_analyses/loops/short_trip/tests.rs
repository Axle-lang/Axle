use std::num::NonZeroU32;

use axle_common::VectorizeHint;
use axle_diagnostics::Span;
use axle_hir_core::ops::ArithOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::LoopUnrollDirective;

use axle_hir::expr::{HirArithBinary, HirAssignExpr, HirCmpBinary, HirLValue};
use axle_hir::program::{GuardOperands, HirFunction};
use axle_hir::stmt::{HirBlock, HirLoopMeta};

use super::*;

const COUNTER: u32 = 0;
const LIMIT: u32 = 1;

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(100), Span::dummy(), HirType::I32, kind)
}

fn local(id: u32) -> HirExpr {
    expr(HirExprKind::Local(LocalId::new(id)))
}

fn literal(n: i128) -> HirExpr {
    expr(HirExprKind::IntLiteral(n))
}

fn guard(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(50),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            signedness: ScalarSignedness::Signed,
        }),
    )
}

fn sum(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    expr(HirExprKind::ArithBinary(HirArithBinary {
        div: Default::default(),
        op: ArithOp::Add,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
        unified_ty: HirType::I32,
        signedness: ScalarSignedness::Signed,
        exactness: Default::default(),
    }))
}

fn assign_counter(value: HirExpr) -> HirStmt {
    let assign = expr(HirExprKind::Assign(HirAssignExpr {
        target: HirLValue::Local(LocalId::new(COUNTER)),
        value: Box::new(value),
    }));
    HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())
}

/// `i = i + by`.
fn advance(by: i128) -> HirStmt {
    assign_counter(sum(local(COUNTER), literal(by)))
}

fn counting_loop(op: CmpOp, step: i128) -> HirWhileStmt {
    loop_over(
        guard(op, local(COUNTER), local(LIMIT)),
        vec![advance(step)],
        HirLoopMeta::default(),
    )
}

fn loop_over(condition: HirExpr, body: Vec<HirStmt>, meta: HirLoopMeta) -> HirWhileStmt {
    HirWhileStmt {
        condition,
        body: HirBlock::new(body, Span::dummy()),
        bounds_prechecks: Vec::new(),
        meta,
    }
}

/// The ranges of `counter <op> limit`: the counter is entered at `start`, and
/// the limit stays inside `limit` at every test.
fn ranges(start: Interval, limit: Interval) -> HirLoopGuardRanges {
    HirLoopGuardRanges {
        first_test: GuardOperands {
            lhs: start,
            rhs: limit,
        },
        every_test: GuardOperands {
            lhs: Interval::top(),
            rhs: limit,
        },
    }
}

/// The directive `run` leaves on `w` when `filed` is what `range` recorded for
/// its guard.
fn directive_after(w: HirWhileStmt, filed: Option<HirLoopGuardRanges>) -> LoopUnrollDirective {
    let guard_id = w.condition.id;
    let mut program = HirProgram::new();
    program.push_function(HirFunction {
        name: "f".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::While(w), Span::dummy())],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    });
    if let Some(filed) = filed {
        program.set_loop_guard_ranges(HashMap::from([(guard_id, filed)]));
    }
    run(&mut program);
    let HirStmtKind::While(done) = &program.functions[0].body.stmts[0].kind else {
        panic!("the fixture body is one `while`");
    };
    done.meta.unroll_directive
}

fn refined_range(op: CmpOp, step: i128, start: i128, limit: (i128, i128)) -> LoopUnrollDirective {
    directive_after(
        counting_loop(op, step),
        Some(ranges(
            Interval::constant(start),
            Interval::range(limit.0, limit.1),
        )),
    )
}

#[test]
fn test_short_trip_inclusive_guard_from_two_to_nine_is_refined() {
    // `i = 2; while (i <= n)` with `n` in [0, 9]: eight iterations at most.
    assert_eq!(
        refined_range(CmpOp::LessEq, 1, 2, (0, 9)),
        LoopUnrollDirective::NoVectorize
    );
}

#[test]
fn test_short_trip_inclusive_guard_one_iteration_past_the_floor_is_left_alone() {
    // `n` in [0, 10] allows nine iterations.
    assert_eq!(
        refined_range(CmpOp::LessEq, 1, 2, (0, 10)),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_wide_bound_is_left_alone() {
    assert_eq!(
        refined_range(CmpOp::LessEq, 1, 2, (0, 100)),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_exclusive_guard_at_the_floor_is_refined() {
    // `i = 2; while (i < n)` with `n` in [0, 10]: i takes 2..=9.
    assert_eq!(
        refined_range(CmpOp::Less, 1, 2, (0, 10)),
        LoopUnrollDirective::NoVectorize
    );
}

#[test]
fn test_short_trip_exclusive_guard_past_the_floor_is_left_alone() {
    assert_eq!(
        refined_range(CmpOp::Less, 1, 2, (0, 11)),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_step_of_two_halves_the_ceiling() {
    // `i = 0; while (i <= n) { i += 2 }`, `n` in [0, 15]: i takes 0, 2, .. 14.
    assert_eq!(
        refined_range(CmpOp::LessEq, 2, 0, (0, 15)),
        LoopUnrollDirective::NoVectorize
    );
    assert_eq!(
        refined_range(CmpOp::LessEq, 2, 0, (0, 16)),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_loop_that_cannot_be_entered_is_refined() {
    assert_eq!(
        refined_range(CmpOp::LessEq, 1, 20, (0, 9)),
        LoopUnrollDirective::NoVectorize
    );
}

#[test]
fn test_short_trip_mirrored_guard_reads_the_counter_on_the_right() {
    let mirrored = loop_over(
        guard(CmpOp::GreaterEq, local(LIMIT), local(COUNTER)),
        vec![advance(1)],
        HirLoopMeta::default(),
    );
    let filed = HirLoopGuardRanges {
        first_test: GuardOperands {
            lhs: Interval::range(0, 9),
            rhs: Interval::constant(2),
        },
        every_test: GuardOperands {
            lhs: Interval::range(0, 9),
            rhs: Interval::top(),
        },
    };
    assert_eq!(
        directive_after(mirrored, Some(filed)),
        LoopUnrollDirective::NoVectorize
    );
}

#[test]
fn test_short_trip_guard_with_no_filed_intervals_is_left_alone() {
    assert_eq!(
        directive_after(counting_loop(CmpOp::LessEq, 1), None),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_unbounded_limit_is_left_alone() {
    let filed = ranges(Interval::constant(2), Interval::range(0, POS_INF));
    assert_eq!(
        directive_after(counting_loop(CmpOp::LessEq, 1), Some(filed)),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_start_that_may_be_negative_is_left_alone() {
    let filed = ranges(Interval::range(-5, 2), Interval::range(0, 9));
    assert_eq!(
        directive_after(counting_loop(CmpOp::LessEq, 1), Some(filed)),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_unreachable_start_is_left_alone() {
    let filed = ranges(Interval::empty(), Interval::range(0, 9));
    assert_eq!(
        directive_after(counting_loop(CmpOp::LessEq, 1), Some(filed)),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_equality_guard_is_left_alone() {
    let w = loop_over(
        guard(CmpOp::NotEq, local(COUNTER), local(LIMIT)),
        vec![advance(1)],
        HirLoopMeta::default(),
    );
    let filed = ranges(Interval::constant(2), Interval::range(0, 9));
    assert_eq!(
        directive_after(w, Some(filed)),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_body_with_a_continue_is_left_alone() {
    // A `continue` reaches the guard without the step, so the count is unbounded.
    let skipping = HirStmt::new(HirStmtKind::Continue, Span::dummy());
    let w = loop_over(
        guard(CmpOp::LessEq, local(COUNTER), local(LIMIT)),
        vec![skipping, advance(1)],
        HirLoopMeta::default(),
    );
    let filed = ranges(Interval::constant(2), Interval::range(0, 9));
    assert_eq!(
        directive_after(w, Some(filed)),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_counter_written_twice_is_left_alone() {
    let w = loop_over(
        guard(CmpOp::LessEq, local(COUNTER), local(LIMIT)),
        vec![advance(1), advance(1)],
        HirLoopMeta::default(),
    );
    let filed = ranges(Interval::constant(2), Interval::range(0, 9));
    assert_eq!(
        directive_after(w, Some(filed)),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_last_statement_that_is_not_an_additive_step_is_left_alone() {
    // `i = n` ends the body: nothing says the counter climbs.
    let w = loop_over(
        guard(CmpOp::LessEq, local(COUNTER), local(LIMIT)),
        vec![assign_counter(local(LIMIT))],
        HirLoopMeta::default(),
    );
    let filed = ranges(Interval::constant(2), Interval::range(0, 9));
    assert_eq!(
        directive_after(w, Some(filed)),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_counting_down_is_left_alone() {
    let filed = ranges(Interval::constant(2), Interval::range(0, 9));
    assert_eq!(
        directive_after(counting_loop(CmpOp::LessEq, -1), Some(filed)),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_source_annotated_loop_keeps_its_directive() {
    let meta = HirLoopMeta {
        vectorize_hint: Some(VectorizeHint::Enable),
        unroll_directive: LoopUnrollDirective::Source(VectorizeHint::Enable),
        ..Default::default()
    };
    let w = loop_over(
        guard(CmpOp::LessEq, local(COUNTER), local(LIMIT)),
        vec![advance(1)],
        meta,
    );
    let filed = ranges(Interval::constant(2), Interval::range(0, 9));
    assert_eq!(
        directive_after(w, Some(filed)),
        LoopUnrollDirective::Source(VectorizeHint::Enable)
    );
}

#[test]
fn test_short_trip_directive_another_rule_chose_is_kept() {
    let meta = HirLoopMeta {
        unroll_directive: LoopUnrollDirective::Disable,
        ..Default::default()
    };
    let w = loop_over(
        guard(CmpOp::LessEq, local(COUNTER), local(LIMIT)),
        vec![advance(1)],
        meta,
    );
    let filed = ranges(Interval::constant(2), Interval::range(0, 9));
    assert_eq!(
        directive_after(w, Some(filed)),
        LoopUnrollDirective::Disable
    );
}

#[test]
fn test_short_trip_loop_with_a_proven_trip_count_is_left_to_loop_unroll() {
    let meta = HirLoopMeta {
        trip_count: HirTripCount::AtMost(NonZeroU32::new(50).expect("50 is non-zero")),
        ..Default::default()
    };
    let w = loop_over(
        guard(CmpOp::LessEq, local(COUNTER), local(LIMIT)),
        vec![advance(1)],
        meta,
    );
    let filed = ranges(Interval::constant(2), Interval::range(0, 9));
    assert_eq!(
        directive_after(w, Some(filed)),
        LoopUnrollDirective::Inherit
    );
}

#[test]
fn test_short_trip_nested_loop_is_reached_through_the_outer_body() {
    let inner = loop_over(
        guard(CmpOp::LessEq, local(COUNTER), local(LIMIT)),
        vec![advance(1)],
        HirLoopMeta::default(),
    );
    let outer = HirWhileStmt {
        condition: expr(HirExprKind::BoolLiteral(true)),
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::While(inner), Span::dummy())],
            Span::dummy(),
        ),
        bounds_prechecks: Vec::new(),
        meta: HirLoopMeta::default(),
    };
    let mut program = HirProgram::new();
    program.push_function(HirFunction {
        name: "f".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::While(outer), Span::dummy())],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    });
    program.set_loop_guard_ranges(HashMap::from([(
        HirNodeId::new(50),
        ranges(Interval::constant(2), Interval::range(0, 9)),
    )]));
    run(&mut program);
    let HirStmtKind::While(outer) = &program.functions[0].body.stmts[0].kind else {
        panic!("the fixture body is one `while`");
    };
    let HirStmtKind::While(inner) = &outer.body.stmts[0].kind else {
        panic!("the outer body is the inner `while`");
    };
    assert_eq!(
        inner.meta.unroll_directive,
        LoopUnrollDirective::NoVectorize
    );
    assert_eq!(outer.meta.unroll_directive, LoopUnrollDirective::Inherit);
}

/// The trip count `run` leaves on a loop the guard intervals bound by `limit`.
fn trip_count_after(op: CmpOp, limit: (i128, i128)) -> HirTripCount {
    let w = counting_loop(op, 1);
    let guard_id = w.condition.id;
    let mut program = HirProgram::new();
    program.push_function(HirFunction {
        name: "f".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::While(w), Span::dummy())],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    });
    program.set_loop_guard_ranges(HashMap::from([(
        guard_id,
        ranges(Interval::constant(2), Interval::range(limit.0, limit.1)),
    )]));
    run(&mut program);
    let HirStmtKind::While(done) = &program.functions[0].body.stmts[0].kind else {
        panic!("the fixture body is one `while`");
    };
    done.meta.trip_count
}

/// The ceiling is stored for every reader of the trip count, not only the one
/// that turns vectorisation off.
#[test]
fn test_short_trip_ceiling_is_stored_as_the_trip_count() {
    assert_eq!(
        trip_count_after(CmpOp::LessEq, (0, 9)),
        HirTripCount::AtMost(NonZeroU32::new(8).expect("a fixture ceiling is positive"))
    );
}

/// A ceiling well past the vector floor is still a proven bound.
#[test]
fn test_short_trip_long_ceiling_is_stored_without_a_directive() {
    assert_eq!(
        trip_count_after(CmpOp::LessEq, (0, 100)),
        HirTripCount::AtMost(NonZeroU32::new(99).expect("a fixture ceiling is positive"))
    );
}
