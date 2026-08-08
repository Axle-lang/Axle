//! The one static trip-count computation over a literal-bounded range.
//!
//! A `lo..hi` / `lo..=hi` whose two bounds are integer literals has an
//! iteration count known at compile time. Two passes need it and must
//! not be able to disagree about which loops are short: the
//! auto-vectoriser's profitability and empty-tail tests
//! (`crate::hir_passes::auto_vectorize::legality`) and the back-edge
//! branch-weight stamp (`crate::hir_analyses::trip_count`). A second
//! spelling of the span arithmetic — in particular a second answer to
//! "does the inclusive `+1` overflow" — would let one pass call a range
//! empty that the other calls enormous.

use axle_hir::HirExpr;

/// The loop's trip count when both bounds are integer literals; `None`
/// when either bound is a runtime value, or when the inclusive `+1`
/// would overflow (`lo..=i64::MAX`).
///
/// A reversed range (`hi < lo`) yields a **negative** count rather than
/// zero — the span, unclamped. Each caller decides what an empty loop
/// means for it: the vectoriser refuses it as degenerate, the branch
/// weight reads it as "the body never runs".
pub(crate) fn static_trip_count(lo: &HirExpr, hi: &HirExpr, inclusive: bool) -> Option<i64> {
    let (lo, hi) = (lo.as_int_literal()?, hi.as_int_literal()?);
    let span = hi.checked_sub(lo)?;
    if inclusive {
        span.checked_add(1)
    } else {
        Some(span)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirExprKind, HirNodeId, HirType, LocalId};

    fn lit(n: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(n),
        )
    }

    fn runtime() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    #[test]
    fn test_static_trip_count_exclusive_range_counts_the_span() {
        assert_eq!(static_trip_count(&lit(0), &lit(8), false), Some(8));
        assert_eq!(static_trip_count(&lit(3), &lit(8), false), Some(5));
    }

    #[test]
    fn test_static_trip_count_inclusive_range_counts_the_endpoint() {
        assert_eq!(static_trip_count(&lit(0), &lit(7), true), Some(8));
    }

    #[test]
    fn test_static_trip_count_runtime_bound_is_unknown() {
        assert_eq!(static_trip_count(&runtime(), &lit(8), false), None);
        assert_eq!(static_trip_count(&lit(0), &runtime(), false), None);
    }

    #[test]
    fn test_static_trip_count_inclusive_max_does_not_overflow() {
        // `0..=i64::MAX` would wrap the `+1` into a negative count, which
        // reads as an empty loop — the opposite of the truth.
        assert_eq!(static_trip_count(&lit(0), &lit(i64::MAX), true), None);
    }

    #[test]
    fn test_static_trip_count_reversed_range_is_negative() {
        assert_eq!(static_trip_count(&lit(10), &lit(0), false), Some(-10));
    }
}
