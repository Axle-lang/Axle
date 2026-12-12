//! The constant trip count of a range — computed once, for every consumer.
//!
//! # Why this is not three lines at each call site
//!
//! It reads like arithmetic anyone can write inline, and it was: the
//! auto-vectoriser derived it to decide whether a vector loop plus its tail
//! beat the scalar loop, and the unroll heuristic derived it again to spot a
//! small `0..K` outer loop. Two derivations of one fact, neither reading the
//! other, each with its own handling of the cases that make the arithmetic
//! interesting — and it *is* interesting in exactly the places a quick inline
//! version gets wrong:
//!
//! - an **inclusive** `lo..=i64::MAX` overflows the `+ 1`;
//! - **reversed** bounds (`10..0`) are an empty loop, not a negative count;
//! - a count that does not fit `u64` is not a count.
//!
//! Each of those has one right answer, and a consumer that gets one wrong
//! either vectorises a loop that should have stayed scalar or refuses one that
//! should not have. Stating the arithmetic once means the answers cannot
//! diverge between consumers, and the edge cases are tested in one place
//! instead of partially at each.
//!
//! Deliberately *not* a stamped HIR field: this is a total function of two
//! literals, identical wherever it is asked, so carrying it on the node would
//! add a thing to keep in sync rather than remove one. What needed to exist
//! once is the arithmetic, not a cached answer.

use crate::expr::HirExpr;

/// The number of iterations of `lo..hi` (or `lo..=hi` when `inclusive`), or
/// `None` when either bound is not a literal — a runtime trip count, which a
/// consumer must treat as "unknown", never as zero.
///
/// Returns `Some(0)` for an empty range: reversed bounds are an empty loop, and
/// a consumer asking "is this worth vectorising" wants a count, not a refusal.
pub fn const_trip_count(lo: &HirExpr, hi: &HirExpr, inclusive: bool) -> Option<u64> {
    let (lo, hi) = (lo.as_int_literal()?, hi.as_int_literal()?);
    // Reversed bounds: an empty loop. Computed before the `+ 1` so an
    // inclusive reversed range cannot report one iteration.
    if hi < lo || (!inclusive && hi == lo) {
        return Some(0);
    }
    // The subtraction is why the payload's width matters here: a span across
    // the full range (`i64::MIN..i64::MAX`) overflows `i64`, and the inclusive
    // `+ 1` overflows again at `lo..=i64::MAX`. Literals arrive as `i128`, whose
    // headroom over every window a literal may denote makes both exact; a
    // literal outside its type's window still refuses instead of wrapping.
    let span = hi.checked_sub(lo)?;
    let count = match inclusive {
        true => span.checked_add(1)?,
        false => span,
    };
    u64::try_from(count).ok()
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirExprKind;

    fn lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(v),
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
    fn test_const_trip_count_exclusive_and_inclusive() {
        assert_eq!(const_trip_count(&lit(0), &lit(8), false), Some(8));
        assert_eq!(
            const_trip_count(&lit(0), &lit(7), true),
            Some(8),
            "an inclusive range counts its endpoint"
        );
        assert_eq!(const_trip_count(&lit(3), &lit(10), false), Some(7));
    }

    #[test]
    fn test_const_trip_count_of_a_runtime_bound_is_unknown_not_zero() {
        // The distinction a consumer must not lose: "unknown" leaves the
        // decision to a runtime-safe default, "zero" would skip the loop.
        assert_eq!(const_trip_count(&runtime(), &lit(8), false), None);
        assert_eq!(const_trip_count(&lit(0), &runtime(), false), None);
    }

    #[test]
    fn test_const_trip_count_empty_ranges_are_zero_not_negative() {
        assert_eq!(const_trip_count(&lit(10), &lit(0), false), Some(0));
        assert_eq!(
            const_trip_count(&lit(10), &lit(0), true),
            Some(0),
            "an inclusive reversed range is still empty — never one iteration"
        );
        assert_eq!(const_trip_count(&lit(5), &lit(5), false), Some(0));
        assert_eq!(const_trip_count(&lit(5), &lit(5), true), Some(1));
    }

    #[test]
    fn test_const_trip_count_of_extreme_literals_is_unknown_not_wrapped() {
        assert_eq!(
            const_trip_count(&lit(i128::MIN), &lit(i128::MAX), false),
            None
        );
        assert_eq!(const_trip_count(&lit(0), &lit(i128::MAX), true), None);
    }

    #[test]
    fn test_const_trip_count_survives_the_arithmetic_that_overflows_i64() {
        // The two cases an inline `hi - lo (+ 1)` gets wrong, and the reason
        // this is computed in `i128`.
        assert_eq!(
            const_trip_count(&lit(0), &lit(i128::from(i64::MAX)), true),
            Some(i64::MAX as u64 + 1),
            "lo..=i64::MAX overflows the +1 in i64"
        );
        assert_eq!(
            const_trip_count(
                &lit(i128::from(i64::MIN)),
                &lit(i128::from(i64::MAX)),
                false
            ),
            Some(u64::MAX),
            "the full span overflows the subtraction in i64"
        );
    }
}
