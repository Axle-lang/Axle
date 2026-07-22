//! Scalar-type range helpers for the interval analysis.
//!
//! Two pure functions the evaluator leans on to keep its transfer functions
//! sound against two's-complement wrap: [`int_type_range`] gives the value
//! window of an integer scalar type, and [`fit_or_top`] collapses a computed
//! interval to ⊤ unless it wholly fits that window (a bound that overflows the
//! type is not a sound value bound). No evaluation state — split out of `eval`
//! so the evaluator stays the routing match and these stay the type algebra.

use axle_hir::HirType;
use axle_sema_kernel::interval::Interval;

/// Keep `v` only when it wholly fits the result type's range `ty_range`; a
/// bound exceeding the type could wrap, so the value is unknown ⇒ ⊤. This is
/// the discipline `+ − × <<` and the narrowing cast share: the interval is an
/// exact bound only when no wrap is possible. `ty_range == None` (non-integer /
/// unknown width) is likewise ⊤.
pub(crate) fn fit_or_top(v: Interval, ty_range: Option<Interval>) -> Interval {
    match ty_range {
        Some(t) if v.le(t) => v,
        _ => Interval::top(),
    }
}

/// The abstract value of `dividend / divisor` when **both** are proven
/// non-negative: `[0, dividend.hi]`. Truncated division of a non-negative
/// dividend by a non-negative divisor is non-negative and no larger than the
/// dividend (`d >= 1 ⇒ x/d <= x`; `d == 0` traps, contributing no value), so
/// the dividend's upper endpoint bounds the quotient. Any operand not proven
/// non-negative yields ⊤ — the signed division keeps its full guard and signed
/// lowering. Closes the interval domain under non-negativity so a chained
/// `(x + n/x) / 2` is provably `>= 0` once the inner `n / x` is.
pub(crate) fn nonneg_div_bound(dividend: Interval, divisor: Interval) -> Interval {
    if !(dividend.is_nonneg() && divisor.is_nonneg()) {
        return Interval::top();
    }
    match dividend {
        Interval::Empty => Interval::Empty,
        Interval::Range { hi, .. } => Interval::nonneg_upto(hi),
    }
}

/// The value range of an integer scalar type — used to decide whether a
/// narrowing cast preserves its operand's range (no bits lost iff the operand
/// already fits the target). `None` for non-integer / unknown-width types,
/// which keeps the caller at ⊤.
pub(crate) fn int_type_range(ty: &HirType) -> Option<Interval> {
    let (lo, hi) = match ty {
        HirType::I8 => (i8::MIN as i128, i8::MAX as i128),
        HirType::I16 => (i16::MIN as i128, i16::MAX as i128),
        HirType::I32 => (i32::MIN as i128, i32::MAX as i128),
        HirType::I64 => (i64::MIN as i128, i64::MAX as i128),
        _ => return None,
    };
    Some(Interval::range(lo, hi))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_sema_kernel::interval::{Interval, NEG_INF, POS_INF};

    #[test]
    fn test_int_type_range_i8_is_the_signed_byte_window() {
        assert_eq!(
            int_type_range(&HirType::I8),
            Some(Interval::range(-128, 127))
        );
    }

    #[test]
    fn test_int_type_range_i16_is_the_signed_halfword_window() {
        assert_eq!(
            int_type_range(&HirType::I16),
            Some(Interval::range(-32768, 32767))
        );
    }

    /// The width the two's-complement wrap bugs live at: an accumulator
    /// widened past `i32::MAX` must be seen to exceed this window.
    #[test]
    fn test_int_type_range_i32_is_the_signed_word_window() {
        assert_eq!(
            int_type_range(&HirType::I32),
            Some(Interval::range(i32::MIN as i128, i32::MAX as i128))
        );
    }

    #[test]
    fn test_int_type_range_i64_is_the_signed_doubleword_window() {
        assert_eq!(
            int_type_range(&HirType::I64),
            Some(Interval::range(i64::MIN as i128, i64::MAX as i128))
        );
    }

    /// A float carries no integer window. `None` is what keeps `fit_or_top`
    /// at ⊤ for float-typed arithmetic rather than inventing a bound.
    #[test]
    fn test_int_type_range_float_is_none() {
        assert_eq!(int_type_range(&HirType::F64), None);
        assert_eq!(int_type_range(&HirType::F32), None);
    }

    /// `bool` / `char` are not integers in this language (see
    /// `HirType::is_integer`), so neither yields a window — a `char` window
    /// would let a cast keep a range the value model does not back.
    #[test]
    fn test_int_type_range_non_integer_scalars_are_none() {
        assert_eq!(int_type_range(&HirType::Bool), None);
        assert_eq!(int_type_range(&HirType::Char), None);
        assert_eq!(int_type_range(&HirType::Unit), None);
    }

    #[test]
    fn test_int_type_range_pointer_shape_is_none() {
        assert_eq!(
            int_type_range(&HirType::HeapOwned(Box::new(HirType::I32))),
            None
        );
    }

    #[test]
    fn test_fit_or_top_interval_inside_the_type_survives() {
        let v = Interval::range(0, 1000);
        assert_eq!(fit_or_top(v, int_type_range(&HirType::I32)), v);
    }

    /// The exact frontier on the high end: an interval whose hi IS the type's
    /// max still fits — no wrap is possible at the boundary value itself.
    /// A rule using `<` instead of `<=` would drop this sound bound.
    #[test]
    fn test_fit_or_top_interval_touching_type_max_survives() {
        let v = Interval::range(0, i32::MAX as i128);
        assert_eq!(fit_or_top(v, int_type_range(&HirType::I32)), v);
    }

    /// One past the frontier: `[0, i32::MAX + 1]` cannot be an `i32`'s value
    /// bound — the concrete value wraps to `i32::MIN`. Collapsing to ⊤ here is
    /// what stops a wrapped accumulator from being credited a positive range
    /// (and its `% C` index from being wrongly elided).
    #[test]
    fn test_fit_or_top_interval_one_past_type_max_is_top() {
        let v = Interval::range(0, i32::MAX as i128 + 1);
        assert_eq!(
            fit_or_top(v, int_type_range(&HirType::I32)),
            Interval::top()
        );
    }

    /// The frontier on the low end, symmetrically: `i32::MIN - 1` wraps to a
    /// positive value.
    #[test]
    fn test_fit_or_top_interval_one_below_type_min_is_top() {
        let v = Interval::range(i32::MIN as i128 - 1, 0);
        assert_eq!(
            fit_or_top(v, int_type_range(&HirType::I32)),
            Interval::top()
        );
    }

    #[test]
    fn test_fit_or_top_interval_touching_type_min_survives() {
        let v = Interval::range(i32::MIN as i128, 0);
        assert_eq!(fit_or_top(v, int_type_range(&HirType::I32)), v);
    }

    /// An unbounded interval fits no finite type window — the shape a widened
    /// loop accumulator takes.
    #[test]
    fn test_fit_or_top_unbounded_interval_is_top() {
        let v = Interval::range(0, POS_INF);
        assert_eq!(
            fit_or_top(v, int_type_range(&HirType::I32)),
            Interval::top()
        );
        assert_eq!(
            fit_or_top(Interval::range(NEG_INF, 0), int_type_range(&HirType::I32)),
            Interval::top()
        );
    }

    /// `[0, +inf)` DOES fit `i64` on this bound model only if `POS_INF` is
    /// inside the i64 window, which it is not (`POS_INF == i128::MAX`) — so
    /// even at the widest integer type an unbounded interval stays ⊤.
    #[test]
    fn test_fit_or_top_unbounded_interval_is_top_even_at_i64() {
        assert_eq!(
            fit_or_top(Interval::range(0, POS_INF), int_type_range(&HirType::I64)),
            Interval::top()
        );
    }

    /// A `None` type range (non-integer / unknown width) is ⊤ regardless of
    /// how tight the value interval is — the caller must not keep a bound it
    /// cannot attribute to a width.
    #[test]
    fn test_fit_or_top_none_type_range_is_top() {
        assert_eq!(fit_or_top(Interval::range(0, 3), None), Interval::top());
    }

    /// A narrower value in a wider type fits; the same value against the type
    /// that cannot hold it does not. The two directions of the one rule, on
    /// one interval.
    #[test]
    fn test_fit_or_top_same_interval_fits_i32_but_not_i8() {
        let v = Interval::range(0, 1000);
        assert_eq!(fit_or_top(v, int_type_range(&HirType::I32)), v);
        assert_eq!(fit_or_top(v, int_type_range(&HirType::I8)), Interval::top());
    }
}
