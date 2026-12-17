//! Whether the addition that forms a lane access's index can wrap.
//!
//! Entry: the loop and the offset of a plain-element access whose index range
//! its guard (restated, or proven by a literal span) covers. Exit: the claim
//! the plan may state about `counter + chain_base + offset` — the sum the vector
//! loop builds — or `None` when it states none.
//!
//! The vector loop only enters a chunk whose last lane is inside the range, so
//! the sum never exceeds the range's end shifted by a non-positive offset, and
//! never goes below the induction's first value shifted by a non-negative one.
//! What those two bounds leave open is the side an offset moves the sum towards:
//!
//! | offset | first value | claim |
//! |---|---|---|
//! | `0` | a non-negative literal | neither signed nor unsigned overflow |
//! | `0` | unknown | no signed overflow: the counter may be negative |
//! | below `0` | a non-negative literal | no signed overflow: mixed signs, while the sum stays above the type's floor |
//! | above `0` | a non-negative literal, and a literal trip count | neither, when the last index fits the type |
//! | any other | | none: a runtime end may sit within the offset of the type's ceiling |

use std::cmp::Ordering;
use std::ops::RangeInclusive;

use super::plan::IndexWrap;
use crate::vectorize::description::{Counter, Loop, Start, Trip};

/// Narrowest and widest counter the claims are stated for, in bits.
const COUNTER_BITS: RangeInclusive<u32> = 2..=64;

impl Loop {
    /// The claim for the access at `offset`, or `None` when the engine makes none.
    pub(in crate::vectorize) fn index_wrap_at(&self, offset: i64) -> Option<IndexWrap> {
        let Counter::Signed { bits } = self.counter else {
            return None;
        };

        if !COUNTER_BITS.contains(&bits) {
            return None;
        }

        let highest = (1i128 << (bits - 1)) - 1;

        let first = match self.start {
            Start::Literal(first) if first >= 0 => Some(i128::from(first)),
            Start::Literal(_) | Start::Unknown => None,
        };

        let offset = i128::from(offset);
        match (offset.cmp(&0), first) {
            (Ordering::Equal, Some(_)) => Some(IndexWrap::NoWrap),
            (Ordering::Equal, None) => Some(IndexWrap::NoSignedWrap),
            (Ordering::Less, Some(first)) => {
                let floor = -highest - 1;
                (first + offset >= floor).then_some(IndexWrap::NoSignedWrap)
            }
            (Ordering::Greater, Some(first)) => {
                let Trip::Constant(count) = self.trip else {
                    return None;
                };

                let last = first
                    .checked_add(i128::from(count))?
                    .checked_add(offset)?
                    .checked_sub(1)?;
                (count > 0 && last <= highest).then_some(IndexWrap::NoWrap)
            }
            (Ordering::Less | Ordering::Greater, None) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vectorize::description::{Bounds, Residual};

    fn loop_of(counter: Counter, start: Start, trip: Trip) -> Loop {
        Loop {
            trip,
            start,
            counter,
            bounds: Bounds::Stable,
            residual: Residual::ScalarOnly,
            nodes: Vec::new(),
            stmts: Vec::new(),
            distinct: Vec::new(),
        }
    }

    const I32: Counter = Counter::Signed { bits: 32 };

    /// One past the largest `i32`: a range this long, shifted by one, leaves the type.
    const PAST_THE_CEILING: u64 = 1 << 31;

    /// The longest `i32`-wide count that, shifted by one, still ends on the
    /// type's largest value.
    const AT_THE_CEILING: u64 = (1 << 31) - 1;

    #[test]
    fn test_wrap_of_offset_zero_from_a_literal_start_is_exact_both_ways() {
        let described = loop_of(I32, Start::Literal(0), Trip::Runtime);
        assert_eq!(described.index_wrap_at(0), Some(IndexWrap::NoWrap));
    }

    #[test]
    fn test_wrap_of_offset_zero_from_an_unknown_start_is_signed_exact_only() {
        let described = loop_of(I32, Start::Unknown, Trip::Runtime);
        assert_eq!(described.index_wrap_at(0), Some(IndexWrap::NoSignedWrap));
    }

    #[test]
    fn test_wrap_of_a_negative_offset_needs_the_literal_start() {
        let known = loop_of(I32, Start::Literal(4), Trip::Runtime);
        assert_eq!(known.index_wrap_at(-1), Some(IndexWrap::NoSignedWrap));
        let unknown = loop_of(I32, Start::Unknown, Trip::Runtime);
        assert_eq!(unknown.index_wrap_at(-1), None);
    }

    #[test]
    fn test_wrap_of_a_positive_offset_needs_a_trip_that_stays_in_the_type() {
        let fits = loop_of(I32, Start::Literal(0), Trip::Constant(100));
        assert_eq!(fits.index_wrap_at(1), Some(IndexWrap::NoWrap));
        let runtime = loop_of(I32, Start::Literal(0), Trip::Runtime);
        assert_eq!(runtime.index_wrap_at(1), None);
        let past = loop_of(I32, Start::Literal(0), Trip::Constant(PAST_THE_CEILING));
        assert_eq!(past.index_wrap_at(1), None);
    }

    #[test]
    fn test_wrap_of_a_positive_offset_at_the_ceiling_is_exact_and_one_past_is_not() {
        // `count = highest` from a zero start puts the last index on `highest`:
        // the claim holds there and nowhere further, so the boundary is the
        // off-by-one an under-stated `last` would cross.
        let at = loop_of(I32, Start::Literal(0), Trip::Constant(AT_THE_CEILING));
        assert_eq!(at.index_wrap_at(1), Some(IndexWrap::NoWrap));
        let past = loop_of(I32, Start::Literal(0), Trip::Constant(PAST_THE_CEILING));
        assert_eq!(past.index_wrap_at(1), None);
    }

    #[test]
    fn test_wrap_of_an_unsigned_or_odd_counter_claims_nothing() {
        let unsigned = loop_of(Counter::Other, Start::Literal(0), Trip::Constant(8));
        assert_eq!(unsigned.index_wrap_at(0), None);
        let odd = loop_of(
            Counter::Signed { bits: 1 },
            Start::Literal(0),
            Trip::Constant(8),
        );
        assert_eq!(odd.index_wrap_at(0), None);
    }
}
