//! Legality and profitability predicates for the auto-vectoriser.
//!
//! The read-only half of [`super`]: given a candidate `for-of`, decide
//! whether rewriting it into a vector loop is *legal* (no bounds guard is
//! silently dropped) and *worth it* (the trip count fills a vector), and
//! pick the lane count. None of these functions build or mutate HIR.

use axle_common::limits::{AUTOVEC_MIN_TRIP_COUNT, SIMD_BASELINE_LANE_BITS};
use axle_common::SimdCapabilities;
use axle_hir::{HirExpr, HirExprKind, HirLocal, VectorElem};

/// Widest lane count whose vector loop the trip count actually fills,
/// starting from the target's widest register and halving down to the
/// 128-bit baseline. `None` leaves the loop scalar.
///
/// Taking the widest register unconditionally would *lose* loops: a
/// 12-iteration loop fills eight `i32` lanes but not sixteen, and
/// [`is_profitable_trip`] would refuse it outright on an AVX-512 host
/// while a baseline host vectorised it. A runtime trip count reports
/// profitable at every width, so it always takes the widest.
pub(super) fn select_lanes(
    caps: SimdCapabilities,
    elem: VectorElem,
    lo: &HirExpr,
    hi: &HirExpr,
    inclusive: bool,
) -> Option<u32> {
    let mut bits = caps.max_lane_bits();
    loop {
        let lanes = bits / elem.bits();
        if lanes >= 2 && is_profitable_trip(lo, hi, inclusive, lanes) {
            return Some(lanes);
        }
        if bits <= SIMD_BASELINE_LANE_BITS {
            return None;
        }
        bits /= 2;
    }
}

/// Constant trip counts below [`AUTOVEC_MIN_TRIP_COUNT`] are not worth a
/// vector loop + tail; leave them scalar. A non-constant trip count is
/// always considered profitable (the tail handles a small remainder).
pub(super) fn is_profitable_trip(lo: &HirExpr, hi: &HirExpr, inclusive: bool, lanes: u32) -> bool {
    // The count itself is `axle_hir::const_trip_count`'s: the inclusive `+ 1`
    // at `i64::MAX`, a reversed range, and a span too wide for `i64` each have
    // one right answer, and this pass is not the only consumer that needs it.
    let Some(count) = axle_hir::const_trip_count(lo, hi, inclusive) else {
        // A runtime trip count is always considered profitable — the tail
        // handles a small remainder.
        return true;
    };
    count >= AUTOVEC_MIN_TRIP_COUNT && count >= u64::from(lanes)
}

/// `true` when the residual loop the rewrite appends after the vector main
/// loop provably runs zero times: both bounds are literals and the trip
/// count is an exact multiple of the vector width, so `n_vec == hi` and
/// `for i of n_vec..hi` is empty.
///
/// Worth testing because the residual is not free. It is emitted with
/// `bounds_prechecks: Vec::new()`, so every access in the cloned body keeps
/// its own runtime guard and its own `axle_panic_oob` block, and no later
/// pass revisits it — three such loops in the `nucleotides` benchmark, none
/// of which can execute.
pub(super) fn tail_is_statically_empty(
    lo: &HirExpr,
    hi: &HirExpr,
    inclusive: bool,
    lanes: u32,
) -> bool {
    let Some(count) = axle_hir::const_trip_count(lo, hi, inclusive) else {
        return false;
    };
    count > 0 && count % u64::from(lanes) == 0
}

/// `true` for a loop bound this pass may duplicate across the main-loop
/// condition and the tail's lower bound without changing semantics: a
/// local read, a parameter, or an integer literal. Anything that could
/// carry a side effect (a call, an index, …) is rejected.
///
/// A `Local` bound is safe to duplicate because the loop body is a
/// single `d[i] = …` store (`super::single_index_assign`) — it reassigns
/// no local, so a bound local holds the same value across both the main
/// loop and the tail. If `single_index_assign` is ever widened to admit
/// multi-statement bodies, this assumption must be revisited.
pub(super) fn is_pure_bound(expr: &HirExpr) -> bool {
    matches!(
        &expr.kind,
        HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::IntLiteral(_)
    )
}

pub(super) fn as_int_literal(expr: &HirExpr) -> Option<i64> {
    match &expr.kind {
        HirExprKind::IntLiteral(n) => Some(*n),
        _ => None,
    }
}

/// Collect every `Index` receiver appearing in the vectorised RHS. Each
/// `s[i]` load becomes a `BoundsCheckPolicy::Elided` `VectorOp::Load`
/// exactly like the destination store, so a source whose scalar load
/// would have trapped must keep the loop scalar. The RHS shape is the one
/// `Vectorizer::build_vec` admits (same-index loads, splat leaves,
/// `+ - *`), so this walk mirrors that structure.
pub(super) fn collect_index_receivers<'e>(expr: &'e HirExpr, out: &mut Vec<&'e HirExpr>) {
    match &expr.kind {
        HirExprKind::Index(ix) => {
            out.push(ix.receiver.as_ref());
            collect_index_receivers(&ix.idx, out);
        }
        HirExprKind::ArithBinary(ab) => {
            collect_index_receivers(&ab.lhs, out);
            collect_index_receivers(&ab.rhs, out);
        }
        _ => {}
    }
}

/// `true` when vectorising an indexed access to `buf` across `[lo, hi)` /
/// `[lo, hi]` cannot drop a runtime bounds guard that the scalar access
/// (store to the destination, or load from a source) would have emitted.
///
/// The vector `Load`/`Store` builtins are `BoundsCheckPolicy::Elided` by
/// contract. The scalar access on a `HeapOwned` buffer from
/// `malloc<T>(N)` is `Checked` when the index is not provably `< N`.
/// Vectorising such an access silently removes the `axle_panic_oob` trap.
///
/// The safe condition: either `buf` has no `static_buf_count` (its
/// scalar access was also unchecked — dynamic-size heap array, or a
/// borrow/arena ref) or `hi ≤ static_buf_count` is proven via constant
/// literals (the scalar access would have been `Elided` anyway).
/// Any other case is left scalar.
pub(super) fn index_bounds_proven_safe(
    buf: &HirExpr,
    hi: &HirExpr,
    inclusive: bool,
    locals: &[HirLocal],
) -> bool {
    // Only `Local(id)` receivers have a `static_buf_count` we can read.
    let local_id = match &buf.kind {
        HirExprKind::Local(id) => *id,
        // Param / borrow / arena-ref: no static size tracked in this
        // pass — treat as safe (the scalar store itself was unchecked or
        // guarded elsewhere by a type-level contract).
        _ => return true,
    };
    let buf_count = match locals.iter().find(|l| l.id == local_id) {
        Some(l) => match l.static_buf_count {
            Some(n) => n,
            // No static count → the scalar store was not guard-elided
            // via `static_buf_count`; treat as safe.
            None => return true,
        },
        None => return true,
    };
    // The scalar store is `Elided` iff `hi` (exclusive upper bound of the
    // iteration) is a literal ≤ buf_count. For inclusive (`lo..=hi`),
    // the exclusive equivalent is `hi + 1`, so the condition is
    // `hi + 1 <= buf_count`, i.e. `hi < buf_count`.
    match as_int_literal(hi) {
        Some(h) if h >= 0 => {
            if inclusive {
                (h as u64) < buf_count
            } else {
                (h as u64) <= buf_count
            }
        }
        // `hi` is runtime or negative → cannot prove safety.
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{ArraySize, HirNodeId, HirType, LocalId, ParamId};

    // ── select_lanes ───────────────────────────────────────────────────

    fn int(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn lanes_for(caps: SimdCapabilities, trip: i64) -> Option<u32> {
        select_lanes(caps, VectorElem::I32, &int(0), &int(trip), false)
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
            select_lanes(avx512, VectorElem::I32, &int(0), &n, false),
            Some(16)
        );
    }

    /// A single lane is not a vector. `i64` at the 128-bit baseline gives
    /// two lanes, which is the narrowest shape worth emitting.
    #[test]
    fn test_select_lanes_refuses_a_one_lane_shape() {
        let baseline = SimdCapabilities::baseline();
        assert_eq!(
            select_lanes(baseline, VectorElem::I64, &int(0), &int(64), false),
            Some(2)
        );
    }

    // ── index_bounds_proven_safe ───────────────────────────────────────

    fn make_local_with_buf(id: u32, count: Option<u64>) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            static_buf_count: count,
            ..HirLocal::default()
        }
    }

    fn local_expr_dyn(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    #[test]
    fn test_index_bounds_proven_safe_no_buf_count_is_safe() {
        // A local without static_buf_count: scalar store was not guarded
        // via static size → vectorisation does not drop any guard.
        let locals = vec![make_local_with_buf(0, None)];
        let dst = local_expr_dyn(0);
        assert!(
            index_bounds_proven_safe(&dst, &lit(16), false, &locals),
            "no static_buf_count → always safe to vectorise"
        );
    }

    #[test]
    fn test_index_bounds_proven_safe_hi_proven_within_buf_is_safe() {
        // buf size = 8, hi = 8 (exclusive), so scalar store was Elided → safe.
        let locals = vec![make_local_with_buf(0, Some(8))];
        let dst = local_expr_dyn(0);
        assert!(
            index_bounds_proven_safe(&dst, &lit(8), false, &locals),
            "hi == buf_count (exclusive) → scalar store was Elided → safe"
        );
    }

    #[test]
    fn test_index_bounds_proven_safe_hi_exceeds_buf_is_unsafe() {
        // buf size = 8, hi = 10 → scalar store was Checked → must not vectorise.
        let locals = vec![make_local_with_buf(0, Some(8))];
        let dst = local_expr_dyn(0);
        assert!(
            !index_bounds_proven_safe(&dst, &lit(10), false, &locals),
            "hi > buf_count → scalar store was Checked → unsafe to vectorise"
        );
    }

    #[test]
    fn test_index_bounds_proven_safe_runtime_hi_is_unsafe() {
        // Runtime hi cannot be proven ≤ buf_count → must leave scalar.
        let locals = vec![make_local_with_buf(0, Some(8))];
        let dst = local_expr_dyn(0);
        let runtime_hi = local_expr(1); // not a literal
        assert!(
            !index_bounds_proven_safe(&dst, &runtime_hi, false, &locals),
            "runtime hi with static_buf_count → cannot prove safety → must leave scalar"
        );
    }

    #[test]
    fn test_index_bounds_proven_safe_inclusive_hi_at_buf_minus_one_is_safe() {
        // Inclusive `0..=7` with buf_count = 8: last index is 7 < 8 → safe.
        let locals = vec![make_local_with_buf(0, Some(8))];
        let dst = local_expr_dyn(0);
        assert!(
            index_bounds_proven_safe(&dst, &lit(7), true, &locals),
            "inclusive hi=7 < buf_count=8 → safe"
        );
    }

    #[test]
    fn test_index_bounds_proven_safe_inclusive_hi_at_buf_count_is_unsafe() {
        // Inclusive `0..=8` with buf_count = 8: last index is 8, out of bounds.
        let locals = vec![make_local_with_buf(0, Some(8))];
        let dst = local_expr_dyn(0);
        assert!(
            !index_bounds_proven_safe(&dst, &lit(8), true, &locals),
            "inclusive hi == buf_count → out-of-bounds → unsafe"
        );
    }

    #[test]
    fn test_index_bounds_proven_safe_non_local_dst_is_safe() {
        // A Param dst has no static_buf_count tracked here → treated as safe.
        let locals = vec![];
        let param_dst = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        );
        assert!(
            index_bounds_proven_safe(&param_dst, &lit(100), false, &locals),
            "non-Local dst → treated as safe (no static_buf_count)"
        );
    }

    fn lit(n: i64) -> HirExpr {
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

    // ── is_profitable_trip ──────────────────────────────────────────

    #[test]
    fn test_is_profitable_trip_runtime_bounds_always_profitable() {
        // A non-literal bound has an unknown trip count — always rewrite
        // (the main loop simply runs zero times for a small runtime `n`).
        assert!(is_profitable_trip(&local_expr(0), &lit(100), false, 4));
        assert!(is_profitable_trip(&lit(0), &local_expr(1), false, 4));
    }

    #[test]
    fn test_is_profitable_trip_below_min_count_is_not_profitable() {
        // count = 4 < AUTOVEC_MIN_TRIP_COUNT (8): leave scalar.
        assert!(!is_profitable_trip(&lit(0), &lit(4), false, 4));
    }

    #[test]
    fn test_is_profitable_trip_at_min_count_is_profitable() {
        // count = 8 == AUTOVEC_MIN_TRIP_COUNT and >= lanes.
        assert_eq!(AUTOVEC_MIN_TRIP_COUNT, 8);
        assert!(is_profitable_trip(&lit(0), &lit(8), false, 4));
    }

    #[test]
    fn test_is_profitable_trip_count_below_lane_width_is_not_profitable() {
        // count = 10 >= min(8) but < lanes(16): a single vector step
        // can't even fill once, so it's not worth it.
        assert!(!is_profitable_trip(&lit(0), &lit(10), false, 16));
    }

    #[test]
    fn test_is_profitable_trip_inclusive_counts_the_endpoint() {
        // `0..=7` is 8 elements — profitable; `0..7` is 7 — not.
        assert!(is_profitable_trip(&lit(0), &lit(7), true, 4));
        assert!(!is_profitable_trip(&lit(0), &lit(7), false, 4));
    }

    #[test]
    fn test_is_profitable_trip_inclusive_max_is_profitable_not_refused() {
        // `0..=i64::MAX` is 2^63 iterations — profitable by any measure. It
        // used to report *not* profitable, because the count was computed in
        // `i64` and the inclusive `+ 1` overflowed; refusing was the safe
        // reaction to arithmetic the pass could not perform, not a judgement
        // about the loop. Computing in `i128` (`axle_hir::const_trip_count`)
        // removes the overflow, so the honest answer replaces the defensive
        // one. Unreachable in practice — no source writes this loop — which is
        // why the wrong answer survived.
        assert!(is_profitable_trip(&lit(0), &lit(i64::MAX), true, 4));
    }

    #[test]
    fn test_is_profitable_trip_reversed_bounds_not_profitable() {
        // hi < lo — degenerate empty/negative span, left scalar.
        assert!(!is_profitable_trip(&lit(10), &lit(0), false, 4));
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
        assert_eq!(as_int_literal(&lit(-5)), Some(-5));
        assert_eq!(as_int_literal(&local_expr(0)), None);
    }

    // ── source bounds ───────────────────────────────────────────────

    fn index_of(recv: HirExpr, idx: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(axle_hir::HirIndexExpr {
                receiver: Box::new(recv),
                idx: Box::new(idx),
                idx_signedness: axle_hir::IndexSignedness::default(),
                check: axle_hir::BoundsCheckPolicy::Checked,
                len_source: axle_hir::HirLenSource::Unknown,
            }),
        )
    }

    #[test]
    fn test_collect_index_receivers_gathers_all_sources() {
        // RHS `s[i] + t[i]` — both source receivers must be collected so
        // their bounds are proven alongside the destination.
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(axle_hir::HirArithBinary {
                signedness: axle_hir::ScalarSignedness::default(),
                op: axle_hir::ArithOp::Add,
                lhs: Box::new(index_of(local_expr_dyn(1), local_expr(0))),
                rhs: Box::new(index_of(local_expr_dyn(2), local_expr(0))),
                unified_ty: HirType::I32,
            }),
        );
        let mut out = Vec::new();
        collect_index_receivers(&rhs, &mut out);
        assert_eq!(out.len(), 2, "both source receivers must be collected");
    }

    #[test]
    fn test_source_buffer_smaller_than_bound_is_unsafe() {
        // Destination is large but a source `s[8]` read with `hi = 100`
        // would over-read; the source must fail the bounds proof so the
        // loop stays scalar and keeps its `axle_panic_oob` trap.
        let locals = vec![make_local_with_buf(1, Some(8))];
        let src = local_expr_dyn(1);
        assert!(
            !index_bounds_proven_safe(&src, &lit(100), false, &locals),
            "source buffer smaller than hi → must leave the loop scalar"
        );
    }
}
