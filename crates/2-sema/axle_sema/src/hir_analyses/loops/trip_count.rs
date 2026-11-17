//! Per-loop trip-count classification — stamps
//! [`axle_hir::HirLoopMeta::trip_count`].
//!
//! Entry: every loop statement in every function body. Exit: each one
//! carries an [`HirTripCount`], which codegen turns into the back-edge
//! `!prof` branch weight and nothing more — it bounds no loop of its own
//! (CONV-001). How often a loop continues rather than exits is a shape
//! fact; a weight attached without one is a habit rather than a claim.
//!
//! # What is proven, and what is not
//!
//! Two shapes are proven, one per kind of induction:
//!
//! - **Additive** — `for x of lo..hi` with two integer-literal bounds,
//!   whose iteration count is the span itself. That count is exact, so the
//!   weight derived from it is exact too.
//! - **Multiplicative** — `while (cap < need) { cap = cap * 2 }`, bounded
//!   by how many times the entry value can be doubled inside its own
//!   integer type. That bound is loose, not exact, and
//!   [`crate::hir_analyses::mul_induction`] carries the reasoning and the positivity
//!   proof it rests on.
//!
//! Every other loop stays [`HirTripCount::Unknown`] and codegen keeps the
//! untightened default — the same weight it carried before this pass
//! existed.
//!
//! The pass is therefore one-sided in the safe direction: a prover that
//! gives up forfeits a refinement and never mis-states one.
//!
//! The same walk stamps [`axle_hir::HirLoopMeta::inclusive_step`], the proof
//! that an inclusive range with a literal bound below its counter type's last
//! value never steps out of the type.

use std::collections::HashMap;
use std::num::NonZeroU32;

use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_block_mut, walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirTripCount,
    HirType, InclusiveStep, LocalId, Reason,
};

use crate::hir_analyses::mul_induction;

/// Walk every function body and stamp `meta.trip_count` on each loop
/// whose iteration count this pass can bound.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        // The multiplicative bound needs the induction variable's integer
        // type for its overflow ceiling, and the local table is the only
        // place that carries it.
        let local_tys: HashMap<LocalId, HirType> =
            f.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
        let mut annotator = TripCountAnnotator { local_tys };
        annotator.visit_block(&mut f.body);
    }
}

struct TripCountAnnotator {
    local_tys: HashMap<LocalId, HirType>,
}

impl HirVisitMut for TripCountAnnotator {
    /// The `While` stamp is applied here rather than in `visit_stmt`
    /// because the positivity proof its bound rests on lives in the
    /// **preceding sibling statement** (`if (cap < 16) { cap = 16; }`),
    /// which a per-statement visit cannot see.
    fn visit_block(&mut self, block: &mut HirBlock) {
        for i in 0..block.stmts.len() {
            if !matches!(block.stmts[i].kind, HirStmtKind::While(_)) {
                continue;
            }
            // Split so the loop and its predecessor are borrowed apart.
            let (before, from_loop) = block.stmts.split_at_mut(i);
            let Some(stmt) = from_loop.first_mut() else {
                continue;
            };
            let HirStmtKind::While(w) = &mut stmt.kind else {
                continue;
            };
            let trip_count = mul_induction::while_trip_count(w, before.last(), &self.local_tys);
            w.meta.set_trip_count(trip_count);
            record_trip(w.condition.id, w.meta.trip_count, "multiplicative while");
        }
        // Canonical descent, so a loop nested in a body, a branch arm, or
        // a block-expression tail is reached exactly as before.
        walk_hir_block_mut(self, block);
    }

    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Canonical descent first, so a loop nested in a body, a branch
        // arm, or a block-expression tail is reached exactly as the
        // sibling per-loop stamps reach it.
        walk_hir_stmt_mut(self, stmt);
        // `DoWhile` / `ForLoop` keep the `Unknown` default: nothing here bounds a loop
        // whose exit test is neither a literal range nor a multiplicative growth test.
        // Writing the default back would obscure that they are unclassified.
        if let HirStmtKind::ForOf(fo) = &mut stmt.kind {
            fo.meta
                .set_trip_count(literal_range_trip_count(&fo.iterable));
            record_trip(fo.iterable.id, fo.meta.trip_count, "literal range");
            fo.meta.set_inclusive_step(inclusive_step_of(&fo.iterable));
        }
    }
}

/// The verdict on the last step of `for x of lo..=hi`; an iterable that is not
/// an integer range keeps the guarded default.
fn inclusive_step_of(iterable: &HirExpr) -> InclusiveStep {
    match (&iterable.kind, &iterable.ty) {
        (HirExprKind::RangeBinary(range), HirType::Range(counter)) => {
            InclusiveStep::for_range(range, counter)
        }
        _ => InclusiveStep::MayLeaveCounterType,
    }
}

/// File one loop's verdict.
///
/// An `Unknown` trip count leaves a loop unweighted and unrollable — and
/// leaves no trace, since the default and the refusal are the same value.
fn record_trip(node: HirNodeId, count: HirTripCount, shape: &'static str) {
    record(move || Decision {
        pass: "trip_count",
        function: None,
        node: Some(node),
        subject: Subject::TripCount,
        outcome: match count {
            HirTripCount::AtMost(_) => Outcome::Applied(Reason::StaticRangeBelowLength),
            HirTripCount::Unknown => Outcome::Declined(Blocker::TripCountUnknown),
        },
        detail: format!("{shape}: {count:?}"),
    });
}

/// The iteration count of `for x of lo..hi` / `lo..=hi` when both bounds
/// are integer literals. Anything else — a runtime bound, a non-range
/// iterable — is [`HirTripCount::Unknown`].
fn literal_range_trip_count(iterable: &HirExpr) -> HirTripCount {
    let HirExprKind::RangeBinary(r) = &iterable.kind else {
        return HirTripCount::Unknown;
    };
    let Some(count) = axle_hir::const_trip_count(&r.lo, &r.hi, r.inclusive) else {
        return HirTripCount::Unknown;
    };
    // Past `u32::MAX` the loop is far beyond any count that could tighten
    // the default weight, so there is nothing to gain by carrying it.
    let Ok(count) = u32::try_from(count) else {
        return HirTripCount::Unknown;
    };
    // An empty range never enters the body, but the header is still visited
    // once and left by the exit edge — which is exactly what `AtMost(1)`
    // weights, so a zero count clamps up rather than being refused.
    HirTripCount::AtMost(NonZeroU32::new(count).unwrap_or(NonZeroU32::MIN))
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirForOfStmt, HirForPattern, HirNodeId, HirRangeBinary, HirType, HirWhileStmt,
        LocalId,
    };

    use super::*;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn lit(n: i128) -> HirExpr {
        expr(HirType::I64, HirExprKind::IntLiteral(n))
    }

    fn runtime_bound() -> HirExpr {
        expr(HirType::I64, HirExprKind::Local(LocalId::new(9)))
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    /// `lo..hi` as the `for-of` iterable expression sema builds.
    fn range(lo: HirExpr, hi: HirExpr, inclusive: bool) -> HirExpr {
        expr(
            HirType::Range(Box::new(HirType::I64)),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive,
                lo: Box::new(lo),
                hi: Box::new(hi),
                signedness: Default::default(),
            }),
        )
    }

    fn for_of(iterable: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable,
                body: block(vec![]),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            Span::dummy(),
        )
    }

    /// Run the annotator over one statement and read the stamp back.
    fn stamped(mut stmt: HirStmt) -> HirTripCount {
        let mut annotator = TripCountAnnotator {
            local_tys: HashMap::new(),
        };
        annotator.visit_stmt(&mut stmt);
        match &stmt.kind {
            HirStmtKind::ForOf(fo) => fo.meta.trip_count,
            HirStmtKind::While(w) => w.meta.trip_count,
            _ => panic!("the test helper is only handed a ForOf or a While"),
        }
    }

    #[test]
    fn test_trip_count_small_literal_range_is_bounded_by_its_span() {
        // `for i of 0..4` runs exactly 4 times — the bound is exact.
        let four = NonZeroU32::new(4).expect("4 is non-zero");
        assert_eq!(
            stamped(for_of(range(lit(0), lit(4), false))),
            HirTripCount::AtMost(four)
        );
    }

    #[test]
    fn test_trip_count_inclusive_range_counts_the_endpoint() {
        // `for i of 0..=7` runs 8 times, not 7.
        let eight = NonZeroU32::new(8).expect("8 is non-zero");
        assert_eq!(
            stamped(for_of(range(lit(0), lit(7), true))),
            HirTripCount::AtMost(eight)
        );
    }

    #[test]
    fn test_trip_count_large_literal_range_is_bounded_by_its_span() {
        // A large count is still exact; the *weight* saturates in codegen,
        // not here — sema states the fact it proved.
        let n = NonZeroU32::new(100_000).expect("100000 is non-zero");
        assert_eq!(
            stamped(for_of(range(lit(0), lit(100_000), false))),
            HirTripCount::AtMost(n)
        );
    }

    #[test]
    fn test_trip_count_empty_range_never_enters_the_body() {
        // `for i of 5..0` is entered once and leaves immediately.
        assert_eq!(
            stamped(for_of(range(lit(5), lit(0), false))),
            HirTripCount::AtMost(NonZeroU32::MIN)
        );
    }

    /// Run the annotator over one statement and read the inclusive-step stamp.
    fn stamped_step(mut stmt: HirStmt) -> InclusiveStep {
        let mut annotator = TripCountAnnotator {
            local_tys: HashMap::new(),
        };
        annotator.visit_stmt(&mut stmt);
        match &stmt.kind {
            HirStmtKind::ForOf(fo) => fo.meta.inclusive_step,
            _ => panic!("the test helper is only handed a ForOf"),
        }
    }

    #[test]
    fn test_inclusive_step_literal_bound_below_type_max_is_stamped_in_type() {
        assert_eq!(
            stamped_step(for_of(range(lit(0), lit(100), true))),
            InclusiveStep::StaysInCounterType
        );
    }

    #[test]
    fn test_inclusive_step_bound_at_type_max_keeps_the_guard() {
        assert_eq!(
            stamped_step(for_of(range(lit(0), lit(i128::from(i64::MAX)), true))),
            InclusiveStep::MayLeaveCounterType
        );
    }

    #[test]
    fn test_inclusive_step_runtime_bound_keeps_the_guard() {
        assert_eq!(
            stamped_step(for_of(range(lit(0), runtime_bound(), true))),
            InclusiveStep::MayLeaveCounterType
        );
    }

    #[test]
    fn test_trip_count_runtime_bound_stays_unknown() {
        // `for i of 0..n` — nothing is proven, so nothing is claimed.
        assert_eq!(
            stamped(for_of(range(lit(0), runtime_bound(), false))),
            HirTripCount::Unknown
        );
    }

    #[test]
    fn test_trip_count_while_loop_stays_unknown() {
        // The doubling-capacity shape: short in fact, unprovable here.
        // It must come out exactly as it did before this pass existed.
        let w = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
                body: block(vec![]),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        assert_eq!(stamped(w), HirTripCount::Unknown);
    }

    #[test]
    fn test_trip_count_nested_loop_is_stamped_through_the_body() {
        // The descent must reach a loop buried in an outer loop's body,
        // or every inner loop silently keeps the default.
        let inner = for_of(range(lit(0), lit(3), false));
        let mut outer = for_of(range(lit(0), runtime_bound(), false));
        if let HirStmtKind::ForOf(fo) = &mut outer.kind {
            fo.body = block(vec![inner]);
        }
        let mut annotator = TripCountAnnotator {
            local_tys: HashMap::new(),
        };
        annotator.visit_stmt(&mut outer);
        let HirStmtKind::ForOf(outer_fo) = &outer.kind else {
            panic!("expected outer ForOf");
        };
        assert_eq!(outer_fo.meta.trip_count, HirTripCount::Unknown);
        let HirStmtKind::ForOf(inner_fo) = &outer_fo.body.stmts[0].kind else {
            panic!("expected inner ForOf");
        };
        let three = NonZeroU32::new(3).expect("3 is non-zero");
        assert_eq!(inner_fo.meta.trip_count, HirTripCount::AtMost(three));
    }

    /// The largest span a `u32` stamp carries is exact, not refused.
    #[test]
    fn test_trip_count_span_of_exactly_u32_max_is_bounded() {
        assert_eq!(
            stamped(for_of(range(lit(0), lit(i128::from(u32::MAX)), false))),
            HirTripCount::AtMost(NonZeroU32::MAX)
        );
    }

    /// One past the `u32` ceiling is refused rather than clamped to it: a clamped
    /// stamp would claim a bound the loop does not have.
    #[test]
    fn test_trip_count_span_past_u32_max_stays_unknown() {
        assert_eq!(
            stamped(for_of(range(lit(0), lit(i128::from(u32::MAX) + 1), false))),
            HirTripCount::Unknown
        );
    }

    /// A span that crosses zero counts its endpoints like any other span.
    #[test]
    fn test_trip_count_negative_lower_bound_counts_across_zero() {
        let five = NonZeroU32::new(5).expect("5 is non-zero");
        assert_eq!(
            stamped(for_of(range(lit(-3), lit(2), false))),
            HirTripCount::AtMost(five)
        );
    }

    /// `5..=3` is empty: it clamps to the single header visit rather than
    /// reporting a negative span.
    #[test]
    fn test_trip_count_reversed_inclusive_range_clamps_to_one() {
        assert_eq!(
            stamped(for_of(range(lit(5), lit(3), true))),
            HirTripCount::AtMost(NonZeroU32::MIN)
        );
    }

    /// An iterable that is not a literal range has no span this pass can read.
    #[test]
    fn test_trip_count_iterable_that_is_not_a_range_stays_unknown() {
        let iterable = expr(
            HirType::Range(Box::new(HirType::I64)),
            HirExprKind::Local(LocalId::new(9)),
        );
        assert_eq!(stamped(for_of(iterable)), HirTripCount::Unknown);
    }
}
