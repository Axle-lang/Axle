//! The iteration ceiling of a counted range, from the intervals of its ends.
//!
//! Entry: the interval of a range's lower end, the interval of its upper end,
//! and whether the upper end belongs. Exit: the most values the range can
//! yield, or a refusal as a value when no finite ceiling exists. Pure and
//! total; a consumer that maps a `lo..hi` expression onto it keeps the
//! expression walk, this crate keeps the arithmetic.

use crate::lattice::{Interval, NEG_INF, POS_INF};

/// Whether the upper end of a range belongs to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeInclusion {
    /// `lo..hi`: the upper end is not yielded.
    Exclusive,
    /// `lo..=hi`: the upper end is the last value yielded.
    Inclusive,
}

impl RangeInclusion {
    /// Whether the upper end is the last value yielded.
    pub fn is_inclusive(self) -> bool {
        match self {
            RangeInclusion::Inclusive => true,
            RangeInclusion::Exclusive => false,
        }
    }
}

impl From<bool> for RangeInclusion {
    /// The inclusion a range node's `inclusive` flag names.
    fn from(inclusive: bool) -> Self {
        match inclusive {
            true => RangeInclusion::Inclusive,
            false => RangeInclusion::Exclusive,
        }
    }
}

/// The most iterations `for v of lo..hi` (`lo..=hi` when `inclusion` is
/// [`RangeInclusion::Inclusive`]) can run when its ends lie in `lo` and `hi`.
///
/// The count grows with the upper end and shrinks with the lower one, so the
/// ceiling is `hi`'s ceiling minus `lo`'s floor (plus one for an inclusive
/// range), never below zero: a reversed range runs no time at all. `None` when
/// that cannot be stated — either interval is empty (an unreachable or
/// contradictory end proves nothing about a count), `lo` has no floor, `hi` has
/// no ceiling, or the subtraction leaves `i128`.
#[must_use]
pub fn trip_ceiling(lo: Interval, hi: Interval, inclusion: RangeInclusion) -> Option<i128> {
    let (Interval::Range { lo: lo_floor, .. }, Interval::Range { hi: hi_ceiling, .. }) = (lo, hi)
    else {
        return None;
    };
    if lo_floor == NEG_INF || hi_ceiling == POS_INF {
        return None;
    }
    let span = hi_ceiling.checked_sub(lo_floor)?;
    let count = match inclusion {
        RangeInclusion::Inclusive => span.checked_add(1)?,
        RangeInclusion::Exclusive => span,
    };
    Some(count.max(0))
}

#[cfg(test)]
mod tests {
    use super::{trip_ceiling, Interval, RangeInclusion, NEG_INF, POS_INF};

    /// Ends the enumeration draws concrete values from.
    const SAMPLE: [i128; 7] = [-3, -1, 0, 1, 2, 5, 9];

    #[test]
    fn test_trip_ceiling_bounded_half_open_is_the_span() {
        let ceiling = trip_ceiling(
            Interval::constant(0),
            Interval::constant(128),
            RangeInclusion::Exclusive,
        );
        assert_eq!(ceiling, Some(128));
    }

    #[test]
    fn test_trip_ceiling_uses_the_loosest_ends_of_each_interval() {
        let ceiling = trip_ceiling(
            Interval::range(2, 4),
            Interval::range(10, 20),
            RangeInclusion::Exclusive,
        );
        assert_eq!(ceiling, Some(18));
    }

    #[test]
    fn test_trip_ceiling_inclusive_adds_the_last_value() {
        let ceiling = trip_ceiling(
            Interval::constant(0),
            Interval::constant(128),
            RangeInclusion::Inclusive,
        );
        assert_eq!(ceiling, Some(129));
    }

    #[test]
    fn test_trip_ceiling_reversed_range_runs_no_time() {
        let half_open = trip_ceiling(
            Interval::constant(9),
            Interval::constant(3),
            RangeInclusion::Exclusive,
        );
        let inclusive = trip_ceiling(
            Interval::constant(9),
            Interval::constant(3),
            RangeInclusion::Inclusive,
        );
        assert_eq!(half_open, Some(0));
        assert_eq!(inclusive, Some(0));
    }

    #[test]
    fn test_trip_ceiling_empty_end_is_unbounded() {
        let bounded = Interval::constant(4);
        let exclusive = RangeInclusion::Exclusive;
        assert_eq!(trip_ceiling(Interval::Empty, bounded, exclusive), None);
        assert_eq!(trip_ceiling(bounded, Interval::Empty, exclusive), None);
    }

    #[test]
    fn test_trip_ceiling_unbounded_side_that_grows_the_count_is_none() {
        let below = Interval::Range { lo: NEG_INF, hi: 4 };
        let above = Interval::Range { lo: 4, hi: POS_INF };
        let exclusive = RangeInclusion::Exclusive;
        assert_eq!(trip_ceiling(below, Interval::constant(9), exclusive), None);
        assert_eq!(trip_ceiling(Interval::constant(0), above, exclusive), None);
    }

    #[test]
    fn test_trip_ceiling_unbounded_side_that_shrinks_the_count_is_finite() {
        // `lo`'s ceiling and `hi`'s floor do not enter the count, so an end
        // open on that side still yields a ceiling.
        let lo = Interval::Range { lo: 0, hi: POS_INF };
        let hi = Interval::Range {
            lo: NEG_INF,
            hi: 10,
        };
        assert_eq!(trip_ceiling(lo, hi, RangeInclusion::Exclusive), Some(10));
    }

    #[test]
    fn test_trip_ceiling_subtraction_overflow_is_none() {
        let lo = Interval::constant(i128::MIN + 1);
        let hi = Interval::constant(i128::MAX - 1);
        assert_eq!(trip_ceiling(lo, hi, RangeInclusion::Exclusive), None);
    }

    #[test]
    fn test_trip_ceiling_inclusive_increment_overflow_is_none() {
        let lo = Interval::constant(0);
        let hi = Interval::constant(i128::MAX - 1);
        // `span` is `i128::MAX - 1`, so `+ 1` still fits; one further does not.
        let inclusive = RangeInclusion::Inclusive;
        assert_eq!(trip_ceiling(lo, hi, inclusive), Some(i128::MAX));
        let lo_below_zero = Interval::constant(-1);
        assert_eq!(trip_ceiling(lo_below_zero, hi, inclusive), None);
    }

    /// The ceiling holds for every concrete pair the two intervals contain.
    #[test]
    fn test_trip_ceiling_bounds_every_concrete_range() {
        for &lo_floor in &SAMPLE {
            for &lo_ceiling in SAMPLE.iter().filter(|&&c| c >= lo_floor) {
                for &hi_floor in &SAMPLE {
                    for &hi_ceiling in SAMPLE.iter().filter(|&&c| c >= hi_floor) {
                        let lo = Interval::range(lo_floor, lo_ceiling);
                        let hi = Interval::range(hi_floor, hi_ceiling);
                        for (inclusion, extra) in [
                            (RangeInclusion::Exclusive, 0_i128),
                            (RangeInclusion::Inclusive, 1_i128),
                        ] {
                            let ceiling = trip_ceiling(lo, hi, inclusion)
                                .expect("both ends are finite, so a ceiling exists");
                            for l in lo_floor..=lo_ceiling {
                                for h in hi_floor..=hi_ceiling {
                                    let actual = (h - l + extra).max(0);
                                    assert!(
                                        actual <= ceiling,
                                        "{l}..{h} ({inclusion:?}) runs {actual} > {ceiling}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
