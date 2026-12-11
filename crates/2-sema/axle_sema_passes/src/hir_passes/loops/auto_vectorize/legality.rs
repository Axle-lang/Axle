//! Legality and profitability predicates for the auto-vectoriser.
//!
//! The read-only half of [`super`]: given a candidate `for-of`, decide
//! whether rewriting it into a vector loop is *worth it* (the trip count
//! fills a vector) and its bounds may be duplicated, and pick the lane
//! count. What the rewrite owes each buffer's bounds guard is
//! [`super::bounds`]'s. None of these functions build or mutate HIR.

use axle_common::limits::{AUTOVEC_MIN_TRIP_COUNT, SIMD_BASELINE_LANE_BITS};
use axle_common::SimdCapabilities;
use axle_hir_core::vector::VectorElem;
use axle_interval::{trip_ceiling, RangeInclusion};

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_facts::int::bounded_slots::BoundedSlots;

use super::bounds::LaneSpan;

/// What one lane choice reads beyond the loop's own span: the widest register the
/// target executes and the function's bounded slots, whose windows give a loop
/// bound a ceiling when it names one.
#[derive(Clone, Copy)]
pub(super) struct LaneTarget<'a> {
    pub(super) caps: SimdCapabilities,
    pub(super) slots: &'a BoundedSlots,
}

/// Widest lane count whose vector loop the trip count actually fills,
/// starting from the target's widest register and halving down to the
/// 128-bit baseline. `None` leaves the loop scalar.
///
/// Taking the widest register unconditionally would *lose* loops: a
/// 12-iteration loop fills eight `i32` lanes but not sixteen, and
/// [`LaneSpan::is_profitable`] would refuse it outright on an AVX-512 host
/// while a baseline host vectorised it. A trip count with no known bound reports
/// profitable at every width, so it always takes the widest.
pub(super) fn select_lanes(
    target: LaneTarget<'_>,
    elem: VectorElem,
    span: LaneSpan<'_>,
) -> Option<u32> {
    let mut bits = target.caps.max_lane_bits();
    loop {
        let lanes = bits / elem.bits();
        if lanes >= 2 && span.is_profitable(lanes, target.slots) {
            return Some(lanes);
        }
        if bits <= SIMD_BASELINE_LANE_BITS {
            return None;
        }
        bits /= 2;
    }
}

impl LaneSpan<'_> {
    /// A trip count, or a ceiling on one, below [`AUTOVEC_MIN_TRIP_COUNT`] is not
    /// worth a vector loop + tail; leave the loop scalar. A trip count with no
    /// known bound is always considered profitable — the tail handles a small
    /// remainder.
    ///
    /// The bound is [`Self::trip_bound`]'s. A ceiling is enough to refuse: a loop
    /// that can run at most `n < lanes` times can never fill one vector, whatever
    /// count it really runs.
    pub(super) fn is_profitable(self, lanes: u32, slots: &BoundedSlots) -> bool {
        let Some(count) = self.trip_bound(slots) else {
            return true;
        };
        count >= AUTOVEC_MIN_TRIP_COUNT && count >= u64::from(lanes)
    }

    /// The most iterations the span can run: the exact count when both bounds are
    /// literals, else the ceiling the windows of the bounds that are premise slots
    /// give. `None` when a bound has no window.
    ///
    /// The exact count is `axle_hir::query::trip_count::const_trip_count`'s: the inclusive `+ 1` at
    /// `i64::MAX`, a reversed range, and a span too wide for `i64` each have one
    /// right answer, and this pass is not the only consumer that needs it.
    fn trip_bound(self, slots: &BoundedSlots) -> Option<u64> {
        if let Some(count) =
            axle_hir::query::trip_count::const_trip_count(self.lo, self.hi, self.inclusive)
        {
            return Some(count);
        }
        let (lo, hi) = (slots.value_of(self.lo)?, slots.value_of(self.hi)?);
        let inclusion = match self.inclusive {
            true => RangeInclusion::Inclusive,
            false => RangeInclusion::Exclusive,
        };
        trip_ceiling(lo, hi, inclusion).and_then(|ceiling| u64::try_from(ceiling).ok())
    }

    /// `true` when the residual loop the rewrite appends after the vector main
    /// loop provably runs zero times: both bounds are literals and the trip
    /// count is an exact multiple of the vector width, so the tail's lower bound
    /// `n_vec` lands past the original upper bound — equal to `hi` for an
    /// exclusive range, `hi + 1` for an inclusive one — and the residual
    /// `n_vec..hi` / `n_vec..=hi` is empty either way.
    ///
    /// Worth testing because the residual is not free. It is emitted with
    /// `bounds_prechecks: Vec::new()`, so every access in the cloned body keeps
    /// its own runtime guard and its own `axle_panic_oob` block, and no later
    /// pass revisits it.
    pub(super) fn tail_is_statically_empty(self, lanes: u32) -> bool {
        let Some(count) =
            axle_hir::query::trip_count::const_trip_count(self.lo, self.hi, self.inclusive)
        else {
            return false;
        };
        count > 0 && count % u64::from(lanes) == 0
    }
}

/// `true` for a loop bound this pass may duplicate across the main-loop
/// condition and the tail's lower bound without changing semantics: a
/// local read, a parameter, or an integer literal. Anything that could
/// carry a side effect (a call, an index, …) is rejected.
///
/// A `Local` bound is safe to duplicate only when the loop body writes no
/// local. The store form's body is a single `d[i] = …` store and writes none;
/// the reduction form's body writes its accumulator, so [`super::reduce`]
/// refuses a reduction whose accumulator is one of the bounds — the residual
/// would otherwise size itself from the folded sum.
///
/// A `const`-global bound arrives already a literal (`hir_passes::const_fold`).
pub(super) fn is_pure_bound(expr: &HirExpr) -> bool {
    matches!(
        &expr.kind,
        HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::IntLiteral(_)
    )
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ty::{BoundedWindow, HirType};

    use axle_hir::expr::{HirAssignExpr, HirLValue};
    use axle_hir::program::{HirFunction, HirLocal};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    // ── select_lanes ───────────────────────────────────────────────────

    fn int(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn span<'e>(lo: &'e HirExpr, hi: &'e HirExpr, inclusive: bool) -> LaneSpan<'e> {
        LaneSpan { lo, hi, inclusive }
    }

    /// `select_lanes` for a function with no premise slot.
    fn select_without_premises(
        caps: SimdCapabilities,
        elem: VectorElem,
        span: LaneSpan<'_>,
    ) -> Option<u32> {
        let slots = BoundedSlots::default();
        select_lanes(
            LaneTarget {
                caps,
                slots: &slots,
            },
            elem,
            span,
        )
    }

    /// [`LaneSpan::is_profitable`] for a function with no premise slot.
    fn profitable(span: LaneSpan<'_>, lanes: u32) -> bool {
        span.is_profitable(lanes, &BoundedSlots::default())
    }

    fn lanes_for(caps: SimdCapabilities, trip: i128) -> Option<u32> {
        select_without_premises(caps, VectorElem::I32, span(&int(0), &int(trip), false))
    }

    #[test]
    fn test_select_lanes_fills_the_widest_register_when_the_trip_allows() {
        let avx512 = SimdCapabilities::from_feature_string("+avx2,+avx512f");
        assert_eq!(lanes_for(avx512, 64), Some(16));
        let avx2 = SimdCapabilities::from_feature_string("+avx2");
        assert_eq!(lanes_for(avx2, 64), Some(8));
        assert_eq!(lanes_for(SimdCapabilities::baseline(), 64), Some(4));
    }

    /// A 12-iteration loop fills eight `i32` lanes but not sixteen. A wide
    /// host must narrow to the width the trip count supports rather than
    /// leave the loop scalar — otherwise AVX-512 would vectorise *less*
    /// than a baseline machine.
    #[test]
    fn test_select_lanes_narrows_to_the_width_the_trip_count_fills() {
        let avx512 = SimdCapabilities::from_feature_string("+avx2,+avx512f");
        assert_eq!(lanes_for(avx512, 12), Some(8));
        assert_eq!(lanes_for(avx512, 5), None);
    }

    /// A runtime trip count is profitable at every width — the scalar tail
    /// mops up whatever the main loop misses — so it takes the widest.
    #[test]
    fn test_select_lanes_takes_the_widest_for_a_runtime_trip_count() {
        let avx512 = SimdCapabilities::from_feature_string("+avx2,+avx512f");
        let n = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        assert_eq!(
            select_without_premises(avx512, VectorElem::I32, span(&int(0), &n, false)),
            Some(16)
        );
    }

    /// A single lane is not a vector. `i64` at the 128-bit baseline gives
    /// two lanes, which is the narrowest shape worth emitting.
    #[test]
    fn test_select_lanes_refuses_a_one_lane_shape() {
        let baseline = SimdCapabilities::baseline();
        assert_eq!(
            select_without_premises(baseline, VectorElem::I64, span(&int(0), &int(64), false)),
            Some(2)
        );
    }

    fn lit(n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    }

    fn local_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    // ── LaneSpan::is_profitable ──────────────────────────────────────────

    #[test]
    fn test_lane_span_is_profitable_runtime_bounds_always_profitable() {
        // A non-literal bound has an unknown trip count — always rewrite
        // (the main loop simply runs zero times for a small runtime `n`).
        assert!(profitable(span(&local_expr(0), &lit(100), false), 4));
        assert!(profitable(span(&lit(0), &local_expr(1), false), 4));
    }

    #[test]
    fn test_lane_span_is_profitable_below_min_count_is_not_profitable() {
        // count = 4 < AUTOVEC_MIN_TRIP_COUNT (8): leave scalar.
        assert!(!profitable(span(&lit(0), &lit(4), false), 4));
    }

    #[test]
    fn test_lane_span_is_profitable_at_min_count_is_profitable() {
        // count = 8 == AUTOVEC_MIN_TRIP_COUNT and >= lanes.
        assert_eq!(AUTOVEC_MIN_TRIP_COUNT, 8);
        assert!(profitable(span(&lit(0), &lit(8), false), 4));
    }

    #[test]
    fn test_lane_span_is_profitable_count_below_lane_width_is_not_profitable() {
        // count = 10 >= min(8) but < lanes(16): a single vector step
        // can't even fill once, so it's not worth it.
        assert!(!profitable(span(&lit(0), &lit(10), false), 16));
    }

    #[test]
    fn test_lane_span_is_profitable_inclusive_counts_the_endpoint() {
        // `0..=7` is 8 elements — profitable; `0..7` is 7 — not.
        assert!(profitable(span(&lit(0), &lit(7), true), 4));
        assert!(!profitable(span(&lit(0), &lit(7), false), 4));
    }

    #[test]
    fn test_lane_span_is_profitable_inclusive_max_is_profitable_not_refused() {
        // `0..=i64::MAX` is 2^63 iterations. The count is computed in `i128`
        // (`axle_hir::query::trip_count::const_trip_count`), so the inclusive `+ 1` cannot
        // overflow where an `i64` count would and report *not* profitable.
        assert!(profitable(
            span(&lit(0), &lit(i128::from(i64::MAX)), true),
            4
        ));
    }

    #[test]
    fn test_lane_span_is_profitable_reversed_bounds_not_profitable() {
        // hi < lo — degenerate empty/negative span, left scalar.
        assert!(!profitable(span(&lit(10), &lit(0), false), 4));
    }

    // ── a bound that is a bounded slot ──────────────────────────────────

    const SLOT: u32 = 0;

    /// The premises of a function whose local 0 is `i32<lo..=hi>`.
    fn slots_with_window(lo: i128, hi: i128, stmts: Vec<HirStmt>) -> BoundedSlots {
        BoundedSlots::of(&HirFunction {
            locals: vec![HirLocal {
                id: LocalId::new(SLOT),
                name: "n".into(),
                ty: HirType::bounded(HirType::I32, BoundedWindow { lo, hi }),
                ..Default::default()
            }],
            body: HirBlock::new(stmts, Span::dummy()),
            ..Default::default()
        })
    }

    /// A loop that runs at most three times can never fill a vector: the window
    /// is a ceiling, and a ceiling under the floor leaves the loop scalar.
    #[test]
    fn test_is_profitable_bound_by_a_window_ceiling_under_the_floor_is_not() {
        let slots = slots_with_window(0, 3, Vec::new());
        let n = local_expr(SLOT);
        assert!(!span(&lit(0), &n, false).is_profitable(4, &slots));
    }

    /// The control: the same shape over a slot with no window is a runtime trip
    /// count and stays profitable.
    #[test]
    fn test_is_profitable_bound_by_an_unwindowed_local_is_profitable() {
        let n = local_expr(SLOT);
        assert!(profitable(span(&lit(0), &n, false), 4));
    }

    /// A ceiling at or above the floor is not a refusal: the loop may run long.
    #[test]
    fn test_is_profitable_bound_by_a_window_ceiling_over_the_floor_is() {
        let slots = slots_with_window(0, 64, Vec::new());
        let n = local_expr(SLOT);
        assert!(span(&lit(0), &n, false).is_profitable(4, &slots));
    }

    /// The frontier: `0..n` with `n <= 8` runs at most eight times, which fills
    /// the floor; `n <= 7` does not.
    #[test]
    fn test_is_profitable_window_ceiling_frontier_is_the_minimum_trip_count() {
        let n = local_expr(SLOT);
        let at_floor = slots_with_window(0, 8, Vec::new());
        assert!(span(&lit(0), &n, false).is_profitable(4, &at_floor));
        let under_floor = slots_with_window(0, 7, Vec::new());
        assert!(!span(&lit(0), &n, false).is_profitable(4, &under_floor));
    }

    /// An inclusive range counts its endpoint in the ceiling.
    #[test]
    fn test_is_profitable_window_ceiling_of_an_inclusive_range_counts_the_endpoint() {
        let n = local_expr(SLOT);
        let slots = slots_with_window(0, 7, Vec::new());
        assert!(span(&lit(0), &n, true).is_profitable(4, &slots));
    }

    /// A slot the body writes states no window, so its bound stays a runtime
    /// trip count and the loop keeps its widest vector.
    #[test]
    fn test_is_profitable_window_of_a_written_slot_is_not_a_ceiling() {
        let write = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(SLOT)),
                    value: Box::new(lit(1)),
                }),
            )),
            Span::dummy(),
        );
        let slots = slots_with_window(0, 3, vec![write]);
        let n = local_expr(SLOT);
        assert!(span(&lit(0), &n, false).is_profitable(4, &slots));
    }

    /// `select_lanes` reads the same ceiling: with no window the loop takes the
    /// widest register, with a ceiling under one lane width it stays scalar.
    #[test]
    fn test_select_lanes_leaves_a_loop_bound_by_a_small_window_scalar() {
        let avx512 = SimdCapabilities::from_feature_string("+avx2,+avx512f");
        let n = local_expr(SLOT);
        let small = slots_with_window(0, 3, Vec::new());
        let target = LaneTarget {
            caps: avx512,
            slots: &small,
        };
        assert_eq!(
            select_lanes(target, VectorElem::I32, span(&lit(0), &n, false)),
            None
        );
        assert_eq!(
            select_without_premises(avx512, VectorElem::I32, span(&lit(0), &n, false)),
            Some(16)
        );
    }

    // ── pure bound / index predicates ───────────────────────────────

    #[test]
    fn test_is_pure_bound_accepts_local_param_literal_only() {
        assert!(is_pure_bound(&local_expr(0)));
        assert!(is_pure_bound(&lit(3)));
        let param = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        );
        assert!(is_pure_bound(&param));
    }

    #[test]
    fn test_is_pure_bound_rejects_side_effecting_expr() {
        let this = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::SelfExpr,
        );
        assert!(
            !is_pure_bound(&this),
            "anything that may carry an effect is rejected"
        );
    }

    #[test]
    fn test_as_int_literal_extracts_only_literals() {
        assert_eq!(lit(-5).as_int_literal(), Some(-5));
        assert_eq!(local_expr(0).as_int_literal(), None);
    }
}
