//! Scalar-type range helpers for the interval analysis — the Axle-side half.
//!
//! Both functions are now one line over a mechanism that lives lower down:
//! [`HirType::int_kind`] says which machine integer a type is, and the kernel's
//! [`Interval::of_kind`] / [`Interval::fit_in`] own the window and the
//! wrap discipline. What stays here is the *mapping*, which is the only part
//! that knows about `HirType` at all.
//!
//! Keeping the two names is deliberate: the evaluator reads as
//! `fit_or_top(v, self_ty_range)` at a dozen sites, and the window it passes is
//! computed once per node rather than per operand.

use axle_hir::HirType;
use axle_sema_kernel::interval::Interval;

/// Keep `v` only when it wholly fits the result type's range `ty_range`; a
/// bound exceeding the type could wrap, so the value is unknown ⇒ ⊤.
/// `ty_range == None` (non-integer / unknown width) is likewise ⊤.
pub(crate) fn fit_or_top(v: Interval, ty_range: Option<Interval>) -> Interval {
    match ty_range {
        Some(t) if v.le(t) => v,
        _ => Interval::top(),
    }
}

/// The value range of an integer scalar type.
///
/// `None` for anything that is not a machine integer, which keeps the caller
/// at ⊤ — including `Bool` and `Char`, which lower to `i1` and a codepoint and
/// are not arithmetic types.
pub(crate) fn int_type_range(ty: &HirType) -> Option<Interval> {
    ty.int_kind().map(Interval::of_kind)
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
