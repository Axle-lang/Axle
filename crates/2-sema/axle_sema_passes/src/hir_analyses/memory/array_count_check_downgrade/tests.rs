//! Unit tests of `array_count_check_downgrade`: which interval proves which guard.

use std::collections::HashMap;

use axle_common::DataInit;
use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayCountCheck, ArrayCountProof, CountCeiling, HirAllocStrategy};
use axle_interval::{Interval, POS_INF};

use axle_hir::expr::{HirExpr, HirExprKind, HirNewArray};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use super::run;

/// The node id of the count expression the fixtures allocate with.
const COUNT_NODE: u32 = 7;
/// An upper bound the interval fixtures prove.
const CEILING: i128 = 100;

fn count() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(COUNT_NODE),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(0),
    )
}

fn new_array() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::NewArray(HirNewArray {
            elem: HirType::I32,
            count: Box::new(count()),
            strategy: HirAllocStrategy::default(),
            count_proof: Box::default(),
            data_init: DataInit::default(),
            supersedes: None,
            confinement: Default::default(),
        }),
    )
}

fn array_repeat() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::ArrayRepeat {
            value: Box::new(count()),
            count: Box::new(count()),
            uninit_ok: false,
            strategy: HirAllocStrategy::default(),
            fill_byte: None,
            headered: true,
            count_proof: Box::default(),
            data_init: Default::default(),
        },
    )
}

/// The proof `run` leaves on `allocation`, with `interval` recorded for the
/// count node.
fn stamped(
    allocation: HirExpr,
    interval: Option<Interval>,
    is_stdlib_build: bool,
) -> ArrayCountProof {
    let mut program = HirProgram::new();
    program.is_stdlib_build = is_stdlib_build;
    if let Some(interval) = interval {
        program.set_nonneg_values(HashMap::from([(HirNodeId::new(COUNT_NODE), interval)]));
    }
    program.push_function(HirFunction {
        name: "mk".into(),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(allocation),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        ..Default::default()
    });
    run(&mut program);
    let stmt = program.functions[0]
        .body
        .stmts
        .first()
        .expect("the fixture body is one statement");
    let HirStmtKind::Expression(expr) = &stmt.kind else {
        panic!("the fixture statement is an expression");
    };
    expr.kind
        .array_count_proof()
        .expect("the fixture is a counted array allocation")
}

fn range(lo: i128, hi: i128) -> Option<Interval> {
    Some(Interval::Range { lo, hi })
}

#[test]
fn test_count_proof_without_an_interval_keeps_both_guards() {
    let proof = stamped(new_array(), None, false);
    assert_eq!(proof.check, ArrayCountCheck::RequireNonNegative);
    assert_eq!(proof.ceiling, CountCeiling::Unproven);
}

#[test]
fn test_count_proof_of_a_nonnegative_range_drops_the_sign_guard_and_bounds_the_count() {
    let proof = stamped(new_array(), range(0, CEILING), false);
    assert_eq!(proof.check, ArrayCountCheck::None);
    assert_eq!(proof.ceiling, CountCeiling::AtMost(CEILING as u64));
}

/// A zero count has a ceiling of zero: the range is bounded, not absent.
#[test]
fn test_count_proof_of_the_constant_zero_is_a_zero_ceiling() {
    let proof = stamped(new_array(), Some(Interval::constant(0)), false);
    assert_eq!(proof.ceiling, CountCeiling::AtMost(0));
}

/// The multiply reads its operand unsigned: a negative floor makes the upper end
/// say nothing about the value it sees.
#[test]
fn test_count_proof_with_a_negative_floor_keeps_both_guards() {
    let proof = stamped(new_array(), range(-1, CEILING), false);
    assert_eq!(proof.check, ArrayCountCheck::RequireNonNegative);
    assert_eq!(proof.ceiling, CountCeiling::Unproven);
}

/// `⊥` says the node is unreachable, a claim about no value.
#[test]
fn test_count_proof_of_the_empty_interval_keeps_both_guards() {
    let proof = stamped(new_array(), Some(Interval::Empty), false);
    assert_eq!(proof.check, ArrayCountCheck::RequireNonNegative);
    assert_eq!(proof.ceiling, CountCeiling::Unproven);
}

/// The floor and the ceiling are separate questions: a count proven non-negative
/// with no finite ceiling must not discharge both guards.
#[test]
fn test_count_proof_of_an_unbounded_range_drops_only_the_sign_guard() {
    let proof = stamped(new_array(), range(0, POS_INF), false);
    assert_eq!(proof.check, ArrayCountCheck::None);
    assert_eq!(proof.ceiling, CountCeiling::Unproven);
}

/// The largest `u64` is still a ceiling; one past it is not representable.
#[test]
fn test_count_proof_ceiling_is_exact_at_the_u64_boundary() {
    let at_limit = stamped(new_array(), range(0, i128::from(u64::MAX)), false);
    let past_limit = stamped(new_array(), range(0, i128::from(u64::MAX) + 1), false);
    assert_eq!(at_limit.ceiling, CountCeiling::AtMost(u64::MAX));
    assert_eq!(past_limit.ceiling, CountCeiling::Unproven);
}

/// A stdlib build stamps a `new T[n]` as a user build does: the proof is never
/// serialised, so nothing it concludes reaches a program it cannot see.
#[test]
fn test_count_proof_on_a_stdlib_build_is_stamped_as_on_a_user_build() {
    let stdlib = stamped(new_array(), range(0, CEILING), true);
    let user = stamped(new_array(), range(0, CEILING), false);
    assert_eq!(stdlib, user);
    assert_eq!(stdlib.check, ArrayCountCheck::None);
}

/// The two counted allocations hold one proof, concluded the same way.
#[test]
fn test_count_proof_is_the_same_for_both_counted_allocations() {
    for interval in [
        None,
        range(0, CEILING),
        range(-1, CEILING),
        range(0, POS_INF),
    ] {
        assert_eq!(
            stamped(new_array(), interval, false),
            stamped(array_repeat(), interval, false),
            "interval {interval:?}"
        );
    }
}

/// The headered `T[n](v)` has the same two guards and is stamped by the same
/// door, so codegen carries no decision of its own for it.
#[test]
fn test_count_proof_reaches_the_headered_array_repeat() {
    let proven = stamped(array_repeat(), range(0, CEILING), false);
    assert_eq!(proven.check, ArrayCountCheck::None);
    assert_eq!(proven.ceiling, CountCeiling::AtMost(CEILING as u64));

    let unproven = stamped(array_repeat(), None, false);
    assert_eq!(unproven.check, ArrayCountCheck::RequireNonNegative);
    assert_eq!(unproven.ceiling, CountCeiling::Unproven);
}
