//! Detector for small-trip `0..K` outer loops (the candidates whose
//! unroll a heavy inner loop should suppress).

use axle_common::limits::SMALL_TRIP_MAX;

use axle_hir::expr::{HirExpr, HirExprKind, HirRangeBinary};

/// `true` when `iter` is `0..K` for a small literal `K`
/// (`1..=SMALL_TRIP_MAX`). The concrete `K` is irrelevant downstream —
/// the caller only needs the membership predicate — so this returns a
/// bool rather than the extracted bound.
pub(super) fn is_small_const_zero_to_n(iter: &HirExpr) -> bool {
    let HirExprKind::RangeBinary(HirRangeBinary {
        inclusive: false,
        lo,
        hi,
        ..
    }) = &iter.kind
    else {
        return false;
    };
    matches!(lo.kind, HirExprKind::IntLiteral(0))
        && matches!(hi.kind, HirExprKind::IntLiteral(n) if (1..=i128::from(SMALL_TRIP_MAX)).contains(&n))
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::RangeSignedness;

    use super::*;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn range(lo: i128, hi: i128, inclusive: bool) -> HirExpr {
        expr(HirExprKind::RangeBinary(HirRangeBinary {
            inclusive,
            lo: Box::new(expr(HirExprKind::IntLiteral(lo))),
            hi: Box::new(expr(HirExprKind::IntLiteral(hi))),
            signedness: RangeSignedness::MixedSigned,
        }))
    }

    #[test]
    fn test_is_small_const_zero_to_n_in_window_is_true() {
        assert!(is_small_const_zero_to_n(&range(0, 4, false)));
    }

    #[test]
    fn test_is_small_const_zero_to_n_upper_bound_inclusive_is_true() {
        // `0..SMALL_TRIP_MAX` (the high edge of the window) qualifies.
        assert!(is_small_const_zero_to_n(&range(
            0,
            i128::from(SMALL_TRIP_MAX),
            false
        )));
    }

    #[test]
    fn test_is_small_const_zero_to_n_above_window_is_false() {
        assert!(!is_small_const_zero_to_n(&range(
            0,
            i128::from(SMALL_TRIP_MAX) + 1,
            false
        )));
    }

    #[test]
    fn test_is_small_const_zero_to_n_nonzero_lo_is_false() {
        assert!(!is_small_const_zero_to_n(&range(1, 4, false)));
    }

    #[test]
    fn test_is_small_const_zero_to_n_inclusive_range_is_false() {
        // `0..=4` is `inclusive: true`, outside the half-open shape.
        assert!(!is_small_const_zero_to_n(&range(0, 4, true)));
    }

    #[test]
    fn test_is_small_const_zero_to_n_zero_trip_is_false() {
        // `0..0` has trip count 0, below the `1..=` window.
        assert!(!is_small_const_zero_to_n(&range(0, 0, false)));
    }

    #[test]
    fn test_is_small_const_zero_to_n_non_range_is_false() {
        assert!(!is_small_const_zero_to_n(&expr(HirExprKind::IntLiteral(4))));
    }

    /// `0..1` is the lowest trip count the window admits: one iteration is still
    /// a loop whose unroll decision the caller must make.
    #[test]
    fn test_is_small_const_zero_to_n_one_trip_is_true() {
        assert!(is_small_const_zero_to_n(&range(0, 1, false)));
    }

    /// A bound that is a variable has no literal trip count, so the window cannot
    /// place it. A pass that accepted any `hi` would call every `0..n` small.
    #[test]
    fn test_is_small_const_zero_to_n_variable_upper_bound_is_false() {
        let iter = expr(HirExprKind::RangeBinary(HirRangeBinary {
            inclusive: false,
            lo: Box::new(expr(HirExprKind::IntLiteral(0))),
            hi: Box::new(expr(HirExprKind::Local(LocalId::new(0)))),
            signedness: RangeSignedness::MixedSigned,
        }));
        assert!(!is_small_const_zero_to_n(&iter));
    }

    /// A negative literal bound is below the window, not a small positive count.
    #[test]
    fn test_is_small_const_zero_to_n_negative_upper_bound_is_false() {
        assert!(!is_small_const_zero_to_n(&range(0, -1, false)));
    }
}
