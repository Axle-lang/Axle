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

use axle_hir_core::ty::HirType;
use axle_interval::Interval;

/// Keep `v` only when it wholly fits the result type's range `ty_range`; a
/// bound exceeding the type could wrap, so the value is unknown ⇒ ⊤.
/// `ty_range == None` (non-integer / unknown width) is likewise ⊤.
pub fn fit_or_top(v: Interval, ty_range: Option<Interval>) -> Interval {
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
///
/// A bounded slot answers its **declared window**, narrower than its kind: the
/// premise is sound because every store into such a slot is checked against the
/// window (`hir_builder::expr::coerce::window_store`), so no value the slot
/// holds lies outside it.
pub fn int_type_range(ty: &HirType) -> Option<Interval> {
    match ty.declared_window().and_then(|declared| declared.window()) {
        Some(window) => Some(window.interval()),
        None => ty.int_kind().map(Interval::of_kind),
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ty::HirType;

    /// Every unsigned window starts at zero and ends one below its power of
    /// two. `u64`'s top is `2^64 - 1`, which the domain holds because the
    /// domain is `i128` — no second, unsigned interval type is needed, and
    /// that is what makes the rest of this file one line.
    #[test]
    fn test_int_type_range_unsigned_windows_start_at_zero() {
        assert_eq!(int_type_range(&HirType::U8), Some(Interval::range(0, 255)));
        assert_eq!(
            int_type_range(&HirType::U16),
            Some(Interval::range(0, 65_535))
        );
        assert_eq!(
            int_type_range(&HirType::U32),
            Some(Interval::range(0, 4_294_967_295))
        );
        assert_eq!(
            int_type_range(&HirType::U64),
            Some(Interval::range(0, 18_446_744_073_709_551_615))
        );
    }

    /// An unsigned window and its signed twin share a width and share nothing
    /// else: `u8` cannot hold -1 and `i8` cannot hold 200. A range analysis
    /// that answered the signed window for a `u8` would prove `x >= -128`,
    /// which is true but useless, and miss `x >= 0`, which is the fact that
    /// elides a bounds check.
    #[test]
    fn test_int_type_range_unsigned_is_not_its_signed_twin() {
        for (signed, unsigned) in [
            (HirType::I8, HirType::U8),
            (HirType::I16, HirType::U16),
            (HirType::I32, HirType::U32),
            (HirType::I64, HirType::U64),
        ] {
            assert_ne!(int_type_range(&signed), int_type_range(&unsigned));
        }
    }

    /// **Unsigned subtraction needs no new rule, and this is why.**
    ///
    /// `a - b` on `u32` with `a < b` wraps upward, so the arithmetic interval
    /// `[lo_a - hi_b, hi_a - lo_b]` is *not* a bound on the register. Nothing
    /// special handles that: `fit_or_top` already crushes to ⊤ any interval
    /// that does not fit wholly inside the type's window, and `[-10, 10]` does
    /// not fit `[0, 4294967295]`.
    ///
    /// It is the same rule that already protects `i32` from its own wrap. A
    /// future reader "optimising" this by keeping the arithmetic interval on
    /// the grounds that unsigned values are non-negative would hand the
    /// bounds-check elider a lower bound of -10 on a value that is 4294967286.
    #[test]
    fn test_fit_or_top_unsigned_subtraction_that_could_wrap_is_top() {
        let u32_window = int_type_range(&HirType::U32);
        let could_wrap = Interval::range(-10, 10);
        assert_eq!(fit_or_top(could_wrap, u32_window), Interval::top());

        // And the same computation that cannot wrap keeps its bound.
        let cannot_wrap = Interval::range(0, 10);
        assert_eq!(fit_or_top(cannot_wrap, u32_window), cannot_wrap);
    }

    /// One past each unsigned window's top is ⊤ — the boundary the wrap
    /// happens at, checked on the exact value rather than a comfortable
    /// distance from it.
    #[test]
    fn test_fit_or_top_one_past_an_unsigned_type_max_is_top() {
        for (ty, max) in [
            (HirType::U8, 255i128),
            (HirType::U16, 65_535),
            (HirType::U32, 4_294_967_295),
            (HirType::U64, 18_446_744_073_709_551_615),
        ] {
            let window = int_type_range(&ty);
            assert_eq!(
                fit_or_top(Interval::range(0, max), window),
                Interval::range(0, max),
                "{ty:?}: its own maximum must fit"
            );
            assert_eq!(
                fit_or_top(Interval::range(0, max + 1), window),
                Interval::top(),
                "{ty:?}: one past the maximum wraps, so it is unknown"
            );
        }
    }

    /// And one *below* zero, which is the boundary the signed types do not
    /// have. `-1` in a `u8` is 255, so an interval reaching -1 says nothing.
    #[test]
    fn test_fit_or_top_one_below_zero_is_top_for_an_unsigned_type() {
        let window = int_type_range(&HirType::U8);
        assert_eq!(
            fit_or_top(Interval::range(0, 10), window),
            Interval::range(0, 10)
        );
        assert_eq!(fit_or_top(Interval::range(-1, 10), window), Interval::top());
    }

    /// `Bool` and `Char` are not arithmetic types, so they have no window and
    /// every caller stays at ⊤. Admitting them would hand the interval domain
    /// a width to do arithmetic on that the language does not offer.
    #[test]
    fn test_int_type_range_bool_and_char_have_no_window() {
        assert_eq!(int_type_range(&HirType::Bool), None);
        assert_eq!(int_type_range(&HirType::Char), None);
        assert_eq!(fit_or_top(Interval::range(0, 1), None), Interval::top());
    }
    use axle_interval::{Interval, NEG_INF, POS_INF};

    use super::*;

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

    /// A bounded slot answers its declared window, not its kind's: the window
    /// is the premise the store check makes true.
    #[test]
    fn test_int_type_range_bounded_slot_is_its_declared_window() {
        let bounded = HirType::bounded(
            HirType::I32,
            axle_hir_core::ty::BoundedWindow { lo: 0, hi: 27 },
        );
        assert_eq!(int_type_range(&bounded), Some(Interval::range(0, 27)));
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
