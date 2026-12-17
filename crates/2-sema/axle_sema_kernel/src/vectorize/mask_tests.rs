//! Unit tests of masks in the vectorisation engine: tests joined, negated and
//! named, where a mask may be read, and what the plan hands back about them.
//!
//! Every node id a test asserts on is named where the node is built, the way
//! [`wins_over`] returns its comparison, so a reordering of a fixture's nodes
//! cannot turn an assertion red without a change of behaviour.

use super::tests::{
    plan_of, refusal_of, target, zip_map, Body, BASELINE_BITS, DESTINATION, F32, I32, I64, I8,
    OTHER_SOURCE, SOURCE, U32,
};
use super::*;

// ── masks: tests joined, negated and named ────────────────────────────────

/// The loads `a[i]`, `b[i]` and the zero a test compares against.
fn operands(body: &mut Body) -> (ExprId, ExprId, ExprId) {
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    (a, b, zero)
}

/// The nodes of [`joined_select`], by what each is.
struct Joined {
    body: Body,
    /// The load `a[i]`, the select's first arm.
    arm: ExprId,
    /// `a[i] > b[i]`.
    first: ExprId,
    /// `b[i] > 0`.
    second: ExprId,
    /// The two comparisons joined.
    join: ExprId,
    /// The select over the join.
    chosen: ExprId,
}

/// `d[i] = (a[i] > b[i]) <op> (b[i] > 0) ? a[i] : b[i]`.
fn joined_select(op: MaskOp) -> Joined {
    let mut body = Body::new();
    let (a, b, zero) = operands(&mut body);
    let first = body.compare(CompareOp::Gt, a, b, I32);
    let second = body.compare(CompareOp::Gt, b, zero, I32);
    let join = body.mask_join(op, first, second, I32);
    let chosen = body.select(join, a, b, I32);
    body.store(DESTINATION, chosen);
    Joined {
        body,
        arm: a,
        first,
        second,
        join,
        chosen,
    }
}

#[test]
fn test_plan_select_over_a_conjunction_of_masks_vectorises() {
    let Joined {
        body,
        arm,
        first,
        second,
        join,
        chosen,
    } = joined_select(MaskOp::And);
    let plan = plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));

    assert!(plan.is_mask(first));
    assert!(plan.is_mask(second));
    assert!(plan.is_mask(join));
    assert!(!plan.is_mask(arm));
    assert!(!plan.is_mask(chosen));
}

#[test]
fn test_plan_select_over_a_disjunction_of_masks_vectorises() {
    let described = joined_select(MaskOp::Or).body.finish(Trip::Runtime);
    assert!(matches!(
        plan(&described, &target(BASELINE_BITS)),
        Verdict::Vectorise(_)
    ));
}

#[test]
fn test_plan_select_over_a_negated_mask_vectorises() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let loses = body.mask_not(wins, I32);
    let chosen = body.select(loses, a, b, I32);
    body.store(DESTINATION, chosen);
    assert!(matches!(
        plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Verdict::Vectorise(_)
    ));
}

/// `let m = a[i] > b[i]; d[i] = m ? a[i] : b[i]; e[i] = m ? b[i] : a[i]`.
#[test]
fn test_plan_a_named_mask_read_by_two_selects_vectorises() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let named = body.bind(0, wins, I32);
    let first = body.select(named, a, b, I32);
    body.store(DESTINATION, first);
    let again = body.node(Expr::Temp(TempId(0)), I32);
    let second = body.select(again, b, a, I32);
    body.store(DESTINATION + 1, second);

    let plan = plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert!(plan.is_mask(named));
    assert!(plan.is_mask(again));
}

/// `let m = a[i] > b[i]; d[i] = m && b[i] > 0 ? a[i] : b[i]`.
#[test]
fn test_plan_a_named_mask_joins_another_test() {
    let mut body = Body::new();
    let (a, b, zero) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let named = body.bind(0, wins, I32);
    let positive = body.compare(CompareOp::Gt, b, zero, I32);
    let both = body.mask_join(MaskOp::And, named, positive, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert!(matches!(
        plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Verdict::Vectorise(_)
    ));
}

/// `let m = a[i] > b[i] && b[i] > 0` names the joined mask itself.
#[test]
fn test_plan_a_named_conjunction_is_a_mask() {
    let mut body = Body::new();
    let (a, b, zero) = operands(&mut body);
    let first = body.compare(CompareOp::Gt, a, b, I32);
    let second = body.compare(CompareOp::Gt, b, zero, I32);
    let both = body.mask_join(MaskOp::And, first, second, I32);
    let named = body.bind(0, both, I32);
    let chosen = body.select(named, a, b, I32);
    body.store(DESTINATION, chosen);

    let plan = plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert!(plan.is_mask(named));
}

#[test]
fn test_plan_refuses_a_named_mask_stored_as_a_value() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let named = body.bind(0, wins, I32);
    body.store(DESTINATION, named);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_named_mask_used_as_an_arm() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let named = body.bind(0, wins, I32);
    let other = body.compare(CompareOp::Lt, a, b, I32);
    let chosen = body.select(other, named, a, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_joined_mask_used_as_a_value() {
    let mut body = Body::new();
    let (a, b, zero) = operands(&mut body);
    let first = body.compare(CompareOp::Gt, a, b, I32);
    let second = body.compare(CompareOp::Gt, b, zero, I32);
    let both = body.mask_join(MaskOp::And, first, second, I32);
    let sum = body.binary(BinaryOp::Add, both, a, I32);
    body.store(DESTINATION, sum);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_select_over_a_temporary_that_is_not_a_mask() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let value = body.bind(0, a, I32);
    let chosen = body.select(value, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskExpected
    );
}

#[test]
fn test_plan_refuses_a_join_of_a_mask_and_a_value() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let both = body.mask_join(MaskOp::And, wins, a, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskExpected
    );
}

#[test]
fn test_plan_refuses_a_join_of_masks_of_two_widths() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let narrow = body.load(SOURCE, 0, I8);
    let other = body.load(OTHER_SOURCE, 0, I8);
    let first = body.compare(CompareOp::Gt, a, b, I32);
    let second = body.compare(CompareOp::Gt, narrow, other, I8);
    let both = body.mask_join(MaskOp::And, first, second, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskWidthMismatch
    );
}

#[test]
fn test_plan_refuses_a_negation_that_changes_the_width() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let loses = body.mask_not(wins, I8);
    let chosen = body.select(loses, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskWidthMismatch
    );
}

/// A mask has a width and no class: negating it in another class of the same
/// width is the same vector.
#[test]
fn test_plan_a_negation_keeps_the_width_of_its_mask_whatever_the_class() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let loses = body.mask_not(wins, U32);
    let chosen = body.select(loses, a, b, I32);
    body.store(DESTINATION, chosen);
    assert!(vectorises(body));
}

#[test]
fn test_plan_refuses_a_mask_that_names_a_later_node() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let forward = body.next_id();
    let loses = body.mask_not(forward, I32);
    let chosen = body.select(loses, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MalformedDescription
    );
}

/// `a[i] > 0 && b[i] > 0 ? 1 : 2` reads `b` for lanes where `a[i] > 0` is
/// false, which the scalar loop skips: only the right clause reads it.
#[test]
fn test_plan_refuses_a_load_only_the_right_clause_reads() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let right = body.load(OTHER_SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    let first = body.compare(CompareOp::Gt, a, zero, I32);
    let second = body.compare(CompareOp::Gt, right, zero, I32);
    let both = body.mask_join(MaskOp::And, first, second, I32);
    let chosen = body.select(both, a, zero, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::SpeculatedLoadUnreached
    );
}

#[test]
fn test_plan_refuses_a_load_only_the_right_of_a_disjunction_reads() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let right = body.load(OTHER_SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    let first = body.compare(CompareOp::Gt, a, zero, I32);
    let second = body.compare(CompareOp::Gt, right, zero, I32);
    let either = body.mask_join(MaskOp::Or, first, second, I32);
    let chosen = body.select(either, a, zero, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::SpeculatedLoadUnreached
    );
}

#[test]
fn test_plan_refuses_a_named_mask_whose_right_clause_alone_reads_a_buffer() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let right = body.load(OTHER_SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    let first = body.compare(CompareOp::Gt, a, zero, I32);
    let second = body.compare(CompareOp::Gt, right, zero, I32);
    let both = body.mask_join(MaskOp::And, first, second, I32);
    let named = body.bind(0, both, I32);
    let chosen = body.select(named, a, zero, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::SpeculatedLoadUnreached
    );
}

/// The left clause is evaluated for every lane, so what it reads is what the
/// arm may read too: only the right clause is speculative.
#[test]
fn test_plan_accepts_an_arm_load_the_left_clause_reads() {
    let mut body = Body::new();
    let left = body.load(SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    let first = body.compare(CompareOp::Gt, left, zero, I32);
    let second = body.compare(CompareOp::Lt, zero, zero, I32);
    let both = body.mask_join(MaskOp::And, first, second, I32);
    let again = body.load(SOURCE, 0, I32);
    let chosen = body.select(both, again, zero, I32);
    body.store(DESTINATION, chosen);
    assert!(matches!(
        plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Verdict::Vectorise(_)
    ));
}

#[test]
fn test_plan_a_right_clause_load_the_left_one_also_reads_vectorises() {
    let described = joined_select(MaskOp::Or).body.finish(Trip::Runtime);
    assert!(matches!(
        plan(&described, &target(BASELINE_BITS)),
        Verdict::Vectorise(_)
    ));
}

// ── masks: the corners ────────────────────────────────────────────────────

/// The comparison `a[i] > b[i]` over fresh loads, and the two loads.
fn wins_over(body: &mut Body) -> (ExprId, ExprId, ExprId) {
    let (a, b, _) = operands(body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    (wins, a, b)
}

fn vectorises(body: Body) -> bool {
    matches!(
        plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Verdict::Vectorise(_)
    )
}

#[test]
fn test_plan_a_double_negation_of_a_mask_vectorises() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let once = body.mask_not(wins, I32);
    let twice = body.mask_not(once, I32);
    let chosen = body.select(twice, a, b, I32);
    body.store(DESTINATION, chosen);
    assert!(vectorises(body));
}

/// A chain is bounded by the visit budget alone: each clause is one more node,
/// not a copy of the arms.
#[test]
fn test_plan_a_chain_of_two_hundred_clauses_vectorises() {
    const CLAUSES: usize = 200;
    let mut body = Body::new();
    let (mut joined, a, b) = wins_over(&mut body);
    for _ in 0..CLAUSES {
        let zero = body.node(Expr::Invariant, I32);
        let next = body.compare(CompareOp::Gt, a, zero, I32);
        joined = body.mask_join(MaskOp::And, joined, next, I32);
    }
    let chosen = body.select(joined, a, b, I32);
    body.store(DESTINATION, chosen);
    assert!(vectorises(body));
}

/// Each layer reads the one below twice, so the paths to the bottom double: the
/// bounded walk refuses, it does not run for ever.
#[test]
fn test_plan_a_mask_built_as_layered_sharing_is_refused_not_walked() {
    const LAYERS: usize = 40;
    let mut body = Body::new();
    let (mut joined, a, b) = wins_over(&mut body);
    for _ in 0..LAYERS {
        joined = body.mask_join(MaskOp::Or, joined, joined, I32);
    }
    let chosen = body.select(joined, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::TooLarge
    );
}

#[test]
fn test_plan_a_mask_of_a_signed_and_an_unsigned_comparison_vectorises() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let unsigned_a = body.load(SOURCE, 0, U32);
    let unsigned_b = body.load(OTHER_SOURCE, 0, U32);
    let above = body.compare(CompareOp::Gt, unsigned_a, unsigned_b, U32);
    let both = body.mask_join(MaskOp::And, wins, above, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert!(vectorises(body));
}

#[test]
fn test_plan_a_mask_of_a_float_and_an_integer_comparison_of_one_width_vectorises() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let x = body.load(SOURCE, 0, F32);
    let y = body.load(OTHER_SOURCE, 0, F32);
    let below = body.compare(CompareOp::Lt, x, y, F32);
    let both = body.mask_join(MaskOp::Or, wins, below, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert!(vectorises(body));
}

#[test]
fn test_plan_a_select_between_floats_under_a_joined_integer_mask_vectorises() {
    let mut body = Body::new();
    let (wins, _, _) = wins_over(&mut body);
    let other = body.compare(CompareOp::Lt, ExprId(0), ExprId(1), I32);
    let both = body.mask_join(MaskOp::And, wins, other, I32);
    let x = body.load(SOURCE, 0, F32);
    let y = body.load(OTHER_SOURCE, 0, F32);
    let chosen = body.select(both, x, y, F32);
    body.store(DESTINATION, chosen);
    assert!(vectorises(body));
}

#[test]
fn test_plan_refuses_a_mask_reduced_into_an_accumulator() {
    let mut body = Body::new();
    let (wins, _, _) = wins_over(&mut body);
    let named = body.bind(0, wins, I32);
    body.reduce(0, ReduceOp::Add, named);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_mask_added_to_a_value() {
    let mut body = Body::new();
    let (wins, a, _) = wins_over(&mut body);
    let sum = body.binary(BinaryOp::Add, a, wins, I32);
    body.store(DESTINATION, sum);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_mask_temporary_negated_as_a_number() {
    let mut body = Body::new();
    let (wins, a, _) = wins_over(&mut body);
    let named = body.bind(0, wins, I32);
    let negated = body.node(
        Expr::Unary {
            op: UnaryOp::Negate,
            operand: named,
        },
        I32,
    );
    let sum = body.binary(BinaryOp::Add, a, negated, I32);
    body.store(DESTINATION, sum);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_mask_temporary_read_before_its_definition() {
    let mut body = Body::new();
    let (_, a, b) = wins_over(&mut body);
    let early = body.node(Expr::Temp(TempId(0)), I32);
    let chosen = body.select(early, a, b, I32);
    body.store(DESTINATION, chosen);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    body.stmts.push(Stmt::Let {
        temp: TempId(0),
        value: wins,
    });
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskExpected
    );
}

#[test]
fn test_plan_refuses_a_mask_temporary_defined_twice() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    for _ in 0..2 {
        body.stmts.push(Stmt::Let {
            temp: TempId(0),
            value: wins,
        });
    }
    let named = body.node(Expr::Temp(TempId(0)), I32);
    let chosen = body.select(named, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::TemporaryNotDefined
    );
}

/// The temporary is read in a lane the `let` did not bind it in.
#[test]
fn test_plan_refuses_a_mask_temporary_read_in_another_lane() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    body.stmts.push(Stmt::Let {
        temp: TempId(0),
        value: wins,
    });
    let misread = body.node(Expr::Temp(TempId(0)), U32);
    let chosen = body.select(misread, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MalformedDescription
    );
}

#[test]
fn test_plan_refuses_a_named_mask_as_wide_as_neither_arm() {
    let mut body = Body::new();
    let narrow = body.load(SOURCE, 0, I8);
    let other = body.load(OTHER_SOURCE, 0, I8);
    let wins = body.compare(CompareOp::Gt, narrow, other, I8);
    let named = body.bind(0, wins, I8);
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, I32);
    let chosen = body.select(named, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskWidthMismatch
    );
}

/// A trap inside a compared operand is as unreachable on a skipped lane as
/// anywhere: the mask does not licence it.
#[test]
fn test_plan_refuses_a_trapping_division_under_a_joined_mask() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let divided = body.node(
        Expr::Binary {
            op: BinaryOp::Div,
            lhs: a,
            rhs: b,
            trap: TrapRisk::May,
        },
        I32,
    );
    let zero = body.node(Expr::Invariant, I32);
    let positive = body.compare(CompareOp::Gt, divided, zero, I32);
    let both = body.mask_join(MaskOp::And, wins, positive, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MayTrap
    );
}

/// `a[i + 1]` read by a mask after the body stored `a[i]`: the vector chunk
/// stores a whole vector before it reads the next lane, which the scalar order
/// had not yet written.
#[test]
fn test_plan_refuses_a_mask_that_reads_what_an_earlier_store_wrote_ahead() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    body.store(SOURCE, a);
    let ahead = body.load(SOURCE, 1, I32);
    let zero = body.node(Expr::Invariant, I32);
    let positive = body.compare(CompareOp::Gt, ahead, zero, I32);
    let named = body.bind(0, positive, I32);
    let chosen = body.select(named, a, zero, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::LoopCarriedDependence
    );
}

#[test]
fn test_plan_a_mask_read_by_two_selects_over_different_arms_vectorises() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let named = body.bind(0, wins, I32);
    let first = body.select(named, a, b, I32);
    body.store(DESTINATION, first);
    let again = body.node(Expr::Temp(TempId(0)), I32);
    let negated = body.mask_not(again, I32);
    let second = body.select(negated, a, b, I32);
    body.store(DESTINATION + 1, second);
    assert!(vectorises(body));
}

#[test]
fn test_plan_a_mask_nested_as_the_condition_of_a_select_arm_vectorises() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let zero = body.node(Expr::Invariant, I32);
    let positive = body.compare(CompareOp::Gt, b, zero, I32);
    let inner = body.select(positive, a, b, I32);
    let outer = body.select(wins, inner, zero, I32);
    body.store(DESTINATION, outer);
    assert!(vectorises(body));
}

#[test]
fn test_plan_counts_the_masks_it_hands_back() {
    let described = joined_select(MaskOp::And).body.finish(Trip::Runtime);
    let plan = plan_of(&described, &target(BASELINE_BITS));
    let comparisons_and_the_join = 3;
    assert_eq!(plan.masks_computed(), comparisons_and_the_join);
}

#[test]
fn test_masks_hold_nothing_for_an_id_that_names_no_node() {
    let described = joined_select(MaskOp::And).body.finish(Trip::Runtime);
    let plan = plan_of(&described, &target(BASELINE_BITS));
    assert!(!plan.is_mask(ExprId(u32::MAX)));
}

// ── masks: the lane rule, the speculation rule, the bounds ────────────────

/// Buffers of the second comparison and the two it is copied out to, each read
/// in one lane only, as `enter` describes a loop.
const SECOND_SOURCE: u32 = 3;
const SECOND_OTHER_SOURCE: u32 = 4;
const SECOND_DESTINATION: u32 = 5;
const SECOND_OTHER_DESTINATION: u32 = 6;

/// `a[i] > b[i]` in the lane `first`, joined with a second pair of buffers
/// compared in the lane `second`; the join is in `lane`, the select over it is
/// in `I32`. Every load under the right clause or an arm names an element the
/// iteration reaches anyway: the second pair is copied out, and the arms are the
/// destination's own old element.
fn joined_across_classes(first: Lane, second: Lane, op: MaskOp, lane: Lane) -> Body {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, first);
    let b = body.load(OTHER_SOURCE, 0, first);
    let x = body.load(SECOND_SOURCE, 0, second);
    let y = body.load(SECOND_OTHER_SOURCE, 0, second);
    let left = body.compare(CompareOp::Gt, a, b, first);
    let right = body.compare(CompareOp::Gt, x, y, second);
    let join = body.mask_join(op, left, right, lane);
    let old = body.load(DESTINATION, 0, I32);
    let chosen = body.select(join, old, old, I32);
    body.store(DESTINATION, chosen);
    body.store(SECOND_DESTINATION, x);
    body.store(SECOND_OTHER_DESTINATION, y);
    body
}

/// A join takes its width from its operands and its class from nothing: the
/// answer is the same whichever operand comes first.
#[test]
fn test_plan_a_join_is_decided_by_widths_whatever_the_operand_order() {
    for (first, second) in [(I32, F32), (F32, I32), (U32, F32), (F32, U32)] {
        let body = joined_across_classes(first, second, MaskOp::And, first);
        assert!(vectorises(body), "{first:?} then {second:?}");
    }
}

/// The node's own lane is held to the operands' width, whichever class it names.
#[test]
fn test_plan_a_join_in_another_class_of_the_same_width_vectorises() {
    let body = joined_across_classes(I32, I32, MaskOp::Or, F32);
    assert!(vectorises(body));
}

#[test]
fn test_plan_refuses_a_join_whose_node_is_wider_than_its_masks() {
    let body = joined_across_classes(I32, I32, MaskOp::And, I64);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskWidthMismatch
    );
}

#[test]
fn test_plan_refuses_a_join_whose_left_mask_is_narrower_than_the_node() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let narrow = body.load(SOURCE, 0, I8);
    let other = body.load(OTHER_SOURCE, 0, I8);
    let below = body.compare(CompareOp::Lt, narrow, other, I8);
    let both = body.mask_join(MaskOp::And, below, wins, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskWidthMismatch
    );
}

/// One refusal for one fault: a value where a mask is expected, whichever
/// reader expected it.
#[test]
fn test_plan_refuses_a_join_whose_left_operand_is_a_value() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let both = body.mask_join(MaskOp::And, a, wins, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskExpected
    );
}

#[test]
fn test_plan_refuses_a_negation_of_a_value() {
    let mut body = Body::new();
    let (_, a, b) = wins_over(&mut body);
    let loses = body.mask_not(a, I32);
    let chosen = body.select(loses, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskExpected
    );
}

/// `x[i] > 0 && (y[i] > 0 && x[i] > 1) ? a[i] : 0`: the load only the inner left
/// clause makes is speculative, because the whole right operand is.
#[test]
fn test_plan_refuses_a_load_only_the_left_clause_of_a_nested_right_operand_reads() {
    let mut body = Body::new();
    let x = body.load(SOURCE, 0, I32);
    let only_inner = body.load(OTHER_SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    let outer_left = body.compare(CompareOp::Gt, x, zero, I32);
    let inner_left = body.compare(CompareOp::Gt, only_inner, zero, I32);
    let inner_right = body.compare(CompareOp::Gt, x, zero, I32);
    let inner = body.mask_join(MaskOp::And, inner_left, inner_right, I32);
    let outer = body.mask_join(MaskOp::And, outer_left, inner, I32);
    let chosen = body.select(outer, x, zero, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::SpeculatedLoadUnreached
    );
}

/// The same chain with the nested operand read by the left clause too is the
/// control: only the speculation rule can tell the two apart.
#[test]
fn test_plan_accepts_a_nested_right_operand_whose_loads_the_left_clause_reads() {
    let mut body = Body::new();
    let x = body.load(SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    let outer_left = body.compare(CompareOp::Gt, x, zero, I32);
    let inner_left = body.compare(CompareOp::Lt, x, zero, I32);
    let inner_right = body.compare(CompareOp::Gt, x, zero, I32);
    let inner = body.mask_join(MaskOp::And, inner_left, inner_right, I32);
    let outer = body.mask_join(MaskOp::And, outer_left, inner, I32);
    let chosen = body.select(outer, x, zero, I32);
    body.store(DESTINATION, chosen);
    assert!(vectorises(body));
}

/// The first `let` names the temporary, so a mask bound first and a value bound
/// second still reads as the mask and the statement checks refuse the second.
#[test]
fn test_plan_a_temporary_defined_twice_is_named_by_its_first_let() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    body.stmts.push(Stmt::Let {
        temp: TempId(0),
        value: wins,
    });
    body.stmts.push(Stmt::Let {
        temp: TempId(0),
        value: a,
    });
    let named = body.node(Expr::Temp(TempId(0)), I32);
    let chosen = body.select(named, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::TemporaryNotDefined
    );
}

#[test]
fn test_plan_refuses_a_comparison_stored_as_a_value() {
    let mut body = Body::new();
    let (wins, _, _) = wins_over(&mut body);
    body.store(DESTINATION, wins);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_mask_compared_as_a_number() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let same = body.compare(CompareOp::Eq, wins, a, I32);
    let chosen = body.select(same, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_mask_converted_to_another_lane() {
    let mut body = Body::new();
    let (wins, _, _) = wins_over(&mut body);
    let widened = body.node(Expr::Convert { operand: wins }, I64);
    body.store(DESTINATION, widened);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

/// The per-node checks run before the mask-use check, so a conversion with no
/// packed form is the reason given for a mask converted to an integer.
#[test]
fn test_plan_a_converted_float_mask_is_refused_for_the_conversion_first() {
    let mut body = Body::new();
    let x = body.load(SOURCE, 0, F32);
    let y = body.load(OTHER_SOURCE, 0, F32);
    let below = body.compare(CompareOp::Lt, x, y, F32);
    let converted = body.node(Expr::Convert { operand: below }, I32);
    body.store(DESTINATION, converted);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::ConversionWithoutPackedForm
    );
}

/// A chain's clauses are walked within the visit budget, past which the loop is
/// refused rather than walked.
#[test]
fn test_plan_a_chain_past_the_visit_budget_is_refused_not_walked() {
    let mut body = Body::new();
    let (mut joined, a, b) = wins_over(&mut body);
    for _ in 0..legality::loads::EXPANSION_LIMIT {
        let zero = body.node(Expr::Invariant, I32);
        let next = body.compare(CompareOp::Gt, a, zero, I32);
        joined = body.mask_join(MaskOp::And, joined, next, I32);
    }
    let chosen = body.select(joined, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::TooLarge
    );
}

/// A named mask read twice is one mask computed: the reads build nothing.
#[test]
fn test_plan_a_named_mask_read_twice_is_computed_once() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let named = body.bind(0, wins, I32);
    let first = body.select(named, a, b, I32);
    body.store(DESTINATION, first);
    let again = body.node(Expr::Temp(TempId(0)), I32);
    let second = body.select(again, b, a, I32);
    body.store(DESTINATION + 1, second);
    let plan = plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert_eq!(plan.masks_computed(), 1);
}

#[test]
fn test_plan_a_loop_without_a_mask_computes_none() {
    let plan = plan_of(&zip_map(Trip::Runtime), &target(BASELINE_BITS));
    assert_eq!(plan.masks_computed(), 0);
}
