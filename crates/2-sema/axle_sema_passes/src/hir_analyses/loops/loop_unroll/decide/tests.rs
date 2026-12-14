//! The unroll ladder on hand-built loops: which rule fires on which shape, and
//! the neighbour of each that must take the other branch, so a rule widened past
//! its argument turns a directive assertion red.

use std::num::NonZeroU32;

use axle_common::limits::{
    AUTOVEC_INTERLEAVE_FACTOR_NONZERO, RANDOM_ACCESS_BOOST_BODY_COST_MAX,
    RANDOM_ACCESS_UNROLL_FACTOR_NONZERO,
};
use axle_common::VectorizeHint;
use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness, RangeSignedness,
};

use axle_hir::expr::{HirExprKind, HirIndexExpr, HirRangeBinary};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use super::*;

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
}

fn local(id: u32) -> HirExpr {
    expr(HirExprKind::Local(LocalId::new(id)))
}

fn empty_body() -> HirBlock {
    HirBlock::new(vec![], Span::dummy())
}

fn at_most(n: u32) -> HirTripCount {
    HirTripCount::AtMost(NonZeroU32::new(n).expect("literal is non-zero"))
}

/// A body holding `arr[v]` with `v != induction` — drives the
/// random-access boost when no source hint is present.
fn random_access_body() -> HirBlock {
    let read = expr(HirExprKind::Index(HirIndexExpr {
        receiver: Box::new(local(2)),
        idx: Box::new(local(1)),
        idx_signedness: IndexSignedness::Signed,
        check: Stamped::conservative(BoundsCheckPolicy::Checked),
        len_source: HirLenSource::Unknown,
        bytes: AccessBytes::default(),
    }));
    HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(read), Span::dummy())],
        Span::dummy(),
    )
}

fn range_0_to(n: i128) -> HirExpr {
    expr(HirExprKind::RangeBinary(HirRangeBinary {
        inclusive: false,
        lo: Box::new(expr(HirExprKind::IntLiteral(0))),
        hi: Box::new(expr(HirExprKind::IntLiteral(n))),
        signedness: RangeSignedness::MixedSigned,
    }))
}

/// `random_access_body` followed by enough filler statements to pass the
/// boost's cost bound.
fn large_random_access_body() -> HirBlock {
    let mut body = random_access_body();
    let filler = RANDOM_ACCESS_BOOST_BODY_COST_MAX as usize;
    body.stmts.extend((0..filler).map(|_| {
        HirStmt::new(
            HirStmtKind::Expression(expr(HirExprKind::IntLiteral(1))),
            Span::dummy(),
        )
    }));
    body
}

/// A call to a non-vector target.
fn a_call() -> HirExpr {
    use axle_hir_core::ids::FunctionId;

    use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget};
    expr(HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::Function(FunctionId::new(0)),
        args: Vec::new(),
        callee_span: Span::dummy(),
        effect: CallEffect::default(),
    }))
}

fn random_access_body_with_call() -> HirBlock {
    let mut body = random_access_body();
    body.stmts.push(HirStmt::new(
        HirStmtKind::Expression(a_call()),
        Span::dummy(),
    ));
    body
}

/// A body holding one `while` whose stamped trip count is `trip_count`.
fn body_with_inner_while(trip_count: HirTripCount) -> HirBlock {
    let inner = HirStmt::new(
        HirStmtKind::While(axle_hir::stmt::HirWhileStmt {
            condition: expr(HirExprKind::BoolLiteral(true)),
            body: empty_body(),
            bounds_prechecks: Vec::new(),
            meta: axle_hir::stmt::HirLoopMeta {
                trip_count,
                ..Default::default()
            },
        }),
        Span::dummy(),
    );
    HirBlock::new(vec![inner], Span::dummy())
}

/// The body `auto_vectorize` emits for its main loop: one vector store.
fn vector_main_body() -> HirBlock {
    use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};

    use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget};
    let store = expr(HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::VectorBuiltin {
            shape: VectorShape::new(VectorElem::F32, 4),
            op: VectorOp::Store,
        },
        args: Vec::new(),
        callee_span: Span::dummy(),
        effect: CallEffect::default(),
    }));
    HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(store), Span::dummy())],
        Span::dummy(),
    )
}

/// The meta of a loop `auto_vectorize` emitted over whole vectors.
fn vector_main(source: Option<VectorizeHint>) -> HirLoopMeta {
    let mut stamped = meta(source, HirTripCount::Unknown);
    stamped.set_role(axle_hir::stmt::LoopRole::VectorMain);
    stamped
}

fn meta(source: Option<VectorizeHint>, trip_count: HirTripCount) -> HirLoopMeta {
    HirLoopMeta {
        vectorize_hint: source,
        trip_count,
        ..Default::default()
    }
}

fn for_of(
    source: Option<VectorizeHint>,
    iterable: HirExpr,
    body: HirBlock,
    trip_count: HirTripCount,
) -> Verdict {
    decide_for_with_induction(
        &meta(source, trip_count),
        &iterable,
        &body,
        Some(LocalId::new(0)),
    )
}

#[test]
fn test_decide_for_with_induction_source_hint_wins_over_heuristic() {
    let v = for_of(
        Some(VectorizeHint::Enable),
        range_0_to(100),
        random_access_body(),
        HirTripCount::Unknown,
    );
    assert_eq!(
        v.directive,
        LoopUnrollDirective::Source(VectorizeHint::Enable)
    );
    assert_eq!(v.cause, Cause::SourceAnnotation);
}

#[test]
fn test_decide_for_with_induction_random_access_boosts() {
    let v = for_of(
        None,
        range_0_to(100),
        random_access_body(),
        HirTripCount::Unknown,
    );
    assert_eq!(
        v.directive,
        LoopUnrollDirective::Boost(RANDOM_ACCESS_UNROLL_FACTOR_NONZERO)
    );
    assert_eq!(v.cause, Cause::GatherBody);
}

#[test]
fn test_decide_for_with_induction_large_body_does_not_boost() {
    let v = for_of(
        None,
        range_0_to(100),
        large_random_access_body(),
        HirTripCount::Unknown,
    );
    assert_eq!(v.directive, LoopUnrollDirective::Inherit);
    assert_eq!(v.cause, Cause::NoRuleApplies);
}

#[test]
fn test_decide_for_with_induction_body_with_call_does_not_boost() {
    let v = for_of(
        None,
        range_0_to(100),
        random_access_body_with_call(),
        HirTripCount::Unknown,
    );
    assert_eq!(v.directive, LoopUnrollDirective::Inherit);
}

#[test]
fn test_decide_for_with_induction_source_hint_wins_over_large_body() {
    let v = for_of(
        Some(VectorizeHint::Enable),
        range_0_to(100),
        large_random_access_body(),
        HirTripCount::Unknown,
    );
    assert_eq!(
        v.directive,
        LoopUnrollDirective::Source(VectorizeHint::Enable)
    );
}

#[test]
fn test_decide_for_with_induction_plain_loop_inherits() {
    let v = for_of(None, range_0_to(100), empty_body(), HirTripCount::Unknown);
    assert_eq!(v.directive, LoopUnrollDirective::Inherit);
}

#[test]
fn test_decide_for_with_induction_small_range_over_unproven_inner_loop_disables() {
    let v = for_of(
        None,
        range_0_to(8),
        body_with_inner_while(HirTripCount::Unknown),
        at_most(8),
    );
    assert_eq!(v.directive, LoopUnrollDirective::Disable);
    assert_eq!(v.cause, Cause::SmallRangeOverHeavyInnerLoop);
}

/// A range below the vectorisation floor around an unproven inner loop is both
/// "too short to vectorise" and "small range over a heavy loop"; the outer
/// unroll cap must win, or it is dead for every trip count under the floor.
#[test]
fn test_decide_for_with_induction_short_range_over_unproven_inner_loop_disables_unroll() {
    let v = for_of(
        None,
        range_0_to(2),
        body_with_inner_while(HirTripCount::Unknown),
        at_most(2),
    );
    assert_eq!(v.directive, LoopUnrollDirective::Disable);
}

#[test]
fn test_decide_for_with_induction_small_range_over_small_inner_loop_inherits() {
    let v = for_of(
        None,
        range_0_to(8),
        body_with_inner_while(at_most(3)),
        at_most(8),
    );
    assert_eq!(v.directive, LoopUnrollDirective::Inherit);
}

#[test]
fn test_decide_for_with_induction_short_trip_count_is_not_vectorised() {
    let v = for_of(None, range_0_to(100), empty_body(), at_most(2));
    assert_eq!(v.directive, LoopUnrollDirective::NoVectorize);
    assert_eq!(v.cause, Cause::TripCountBelowVectorFloor);
}

/// The unroll ladder calls a loop too short strictly below the floor and long
/// enough at the floor itself.
#[test]
fn test_too_short_to_vectorize_is_strictly_below_the_floor() {
    let floor = u32::try_from(AUTOVEC_MIN_TRIP_COUNT).expect("the floor fits in u32");

    assert!(
        too_short_to_vectorize(at_most(floor - 1)),
        "one below the floor is too short"
    );
    assert!(
        !too_short_to_vectorize(at_most(floor)),
        "the floor itself is long enough"
    );
    assert!(
        !too_short_to_vectorize(at_most(floor + 1)),
        "above the floor is long enough"
    );
}

#[test]
fn test_decide_no_induction_source_hint_wins() {
    let v = decide_no_induction(
        &meta(Some(VectorizeHint::Disable), HirTripCount::Unknown),
        &empty_body(),
    );
    assert_eq!(
        v.directive,
        LoopUnrollDirective::Source(VectorizeHint::Disable)
    );
    assert_eq!(v.cause, Cause::SourceAnnotation);
}

#[test]
fn test_decide_no_induction_plain_loop_inherits() {
    let v = decide_no_induction(&meta(None, HirTripCount::Unknown), &empty_body());
    assert_eq!(v.directive, LoopUnrollDirective::Inherit);
    assert_eq!(v.cause, Cause::NoRuleApplies);
}

#[test]
fn test_decide_no_induction_short_trip_count_is_not_vectorised() {
    let v = decide_no_induction(&meta(None, at_most(2)), &empty_body());
    assert_eq!(v.directive, LoopUnrollDirective::NoVectorize);
    assert_eq!(v.cause, Cause::TripCountBelowVectorFloor);
}

/// The vector main loop `auto_vectorize` emits is latency-bound with one op per
/// iteration; it gets the interleave boost.
#[test]
fn test_decide_no_induction_boosts_the_vector_main_loop() {
    let v = decide_no_induction(&vector_main(None), &empty_body());
    assert_eq!(
        v.directive,
        LoopUnrollDirective::Boost(AUTOVEC_INTERLEAVE_FACTOR_NONZERO)
    );
    assert_eq!(v.cause, Cause::VectorMainLoop);
}

/// The boost is read off the stamp: a body that only looks like the rewrite's
/// output, in a loop no pass stamped, is an ordinary loop.
#[test]
fn test_decide_no_induction_unstamped_vector_body_is_not_boosted() {
    let v = decide_no_induction(&meta(None, HirTripCount::Unknown), &vector_main_body());
    assert_eq!(v.directive, LoopUnrollDirective::Inherit);
    assert_eq!(v.cause, Cause::NoRuleApplies);
}

/// A source `@vectorize` still outranks the interleave boost.
#[test]
fn test_decide_no_induction_source_hint_wins_over_vector_main_boost() {
    let v = decide_no_induction(&vector_main(Some(VectorizeHint::Disable)), &empty_body());
    assert_eq!(
        v.directive,
        LoopUnrollDirective::Source(VectorizeHint::Disable)
    );
}
