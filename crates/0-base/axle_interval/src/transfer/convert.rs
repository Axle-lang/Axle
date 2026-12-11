//! Integer-to-integer conversion transfer for [`Interval`].
//!
//! A conversion reads its operand as a value of the source kind and answers the
//! value the target kind holds. The machine does it the one way Rust's `as`
//! does: a widening sign-extends from a signed source and zero-extends from an
//! unsigned one, a truncation keeps the low bits, and a same-width conversion
//! reinterprets the bits. All three are "the value modulo `2^bits`, read in the
//! target's window", so a single rule covers them and no case is split on width
//! or signedness.
//!
//! Where the operand does not fit the target the conversion has two readings,
//! named by [`OutOfRange`]: it wraps, or it traps and so never produces the
//! value. The caller says which; the domain does not guess from a cast's name.
//!
//! Entry: any interval, ⊥ included (it stays ⊥). Exit: an interval inside the
//! target's window whenever the answer is not the operand itself.

use axle_common::IntKind;

use crate::lattice::{Interval, NEG_INF, POS_INF};

/// What a conversion does with a value its target kind cannot hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutOfRange {
    /// The value is reduced modulo the target width and execution goes on.
    Wraps,
    /// The conversion aborts, so only values the target holds get past it.
    Traps,
}

/// One integer conversion: the kind read from, the kind produced, and what an
/// unrepresentable value does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntConversion {
    /// The kind the operand is a value of.
    pub from: IntKind,
    /// The kind the result is a value of.
    pub to: IntKind,
    /// The reading of a value `to` cannot hold.
    pub out_of_range: OutOfRange,
}

impl Interval {
    /// `self` converted as `conversion` says.
    ///
    /// The operand is first read as a value of the source kind: an interval
    /// reaching past that window is reduced into it, as the machine holds it. A
    /// result that fits the target is the operand unchanged — a
    /// value-preserving conversion, including `[0, 15]` from `u32` to `i32`. A
    /// signed operand that reaches below zero converted to an unsigned kind
    /// does **not** fit, and its negatives land at the top of the target
    /// window.
    ///
    /// For [`OutOfRange::Traps`] the unrepresentable values never reach the
    /// result, so it is the meet with the target window. For
    /// [`OutOfRange::Wraps`] the result is the exact wrapped image when the
    /// operand lies in one lap of the target's modulus, and the whole target
    /// window otherwise: any wrapped value lands in it, and an image that
    /// straddles the wrap point is not one contiguous range.
    #[must_use]
    pub fn converted(self, conversion: IntConversion) -> Interval {
        let IntConversion {
            from,
            to,
            out_of_range,
        } = conversion;
        let operand = self.as_value_of(from);
        let target = Interval::of_kind(to);
        if operand.le(target) {
            return operand;
        }
        match out_of_range {
            OutOfRange::Traps => operand.meet(target),
            OutOfRange::Wraps => operand.wrapped_into(to).unwrap_or(target),
        }
    }

    /// `self` read as a value of `kind`. An interval inside the window is that
    /// value. One reaching past it is what an analysis that did not wrap would
    /// claim, and the machine value is its image modulo the width: it is reduced
    /// like a wrapping conversion, never met with the window, since a meet could
    /// come out empty and an empty interval satisfies every obligation.
    fn as_value_of(self, kind: IntKind) -> Interval {
        let window = Interval::of_kind(kind);
        match self.le(window) {
            true => self,
            false => self.wrapped_into(kind).unwrap_or(window),
        }
    }

    /// The image of a finite interval under reduction into `to`'s window, when
    /// every member falls in the same lap of the modulus; `None` when it does
    /// not, or when an endpoint is unbounded or the arithmetic overflows.
    fn wrapped_into(self, to: IntKind) -> Option<Interval> {
        let Interval::Range { lo, hi } = self else {
            return Some(Interval::Empty);
        };
        if lo == NEG_INF || hi == POS_INF {
            return None;
        }
        let modulus = 1i128.checked_shl(to.bits())?;
        let lap = |value: i128| -> Option<i128> {
            let above_window_floor = value.checked_sub(to.min())?;
            Some(above_window_floor.div_euclid(modulus))
        };
        let first_lap = lap(lo)?;
        if first_lap != lap(hi)? {
            return None;
        }
        let shift = first_lap.checked_mul(modulus)?;
        Some(Interval::range(
            lo.checked_sub(shift)?,
            hi.checked_sub(shift)?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The value Rust's own `as` produces for `value` (a member of the source
    /// window) converted to `to`; independent of [`IntKind::wrap`].
    fn rust_as(value: i128, to: IntKind) -> i128 {
        match (to.bits(), to.is_signed()) {
            (8, true) => value as i8 as i128,
            (16, true) => value as i16 as i128,
            (32, true) => value as i32 as i128,
            (64, true) => value as i64 as i128,
            (8, false) => value as u8 as i128,
            (16, false) => value as u16 as i128,
            (32, false) => value as u32 as i128,
            (64, false) => value as u64 as i128,
            (width, _) => panic!("no primitive of {width} bits"),
        }
    }

    /// Boundary values of every kind that lie inside `kind`'s window.
    fn ladder(kind: IntKind) -> Vec<i128> {
        let mut values = vec![-1, 0, 1];
        for other in IntKind::ALL {
            for edge in [other.min(), other.max()] {
                values.extend([edge - 1, edge, edge + 1]);
            }
        }
        values.retain(|v| kind.contains(*v));
        values.sort_unstable();
        values.dedup();
        values
    }

    /// Endpoints worth building intervals from: every value of an 8-bit kind,
    /// the boundary ladder for a wider one.
    fn endpoints(kind: IntKind) -> Vec<i128> {
        match kind.bits() {
            8 => (kind.min()..=kind.max()).collect(),
            _ => ladder(kind),
        }
    }

    /// Members of `[lo, hi]` to test: all of them when few, an even sample plus
    /// the ladder values and both ends otherwise.
    fn sample(lo: i128, hi: i128, ladder: &[i128]) -> Vec<i128> {
        const EXHAUSTIVE_LEN: i128 = 256;
        const SAMPLES_PER_INTERVAL: i128 = 64;
        let len = hi - lo + 1;
        let stride = match len <= EXHAUSTIVE_LEN {
            true => 1,
            false => len / SAMPLES_PER_INTERVAL,
        };
        let mut points: Vec<i128> = (lo..=hi).step_by(stride as usize).collect();
        points.push(hi);
        points.extend(ladder.iter().copied().filter(|v| (lo..=hi).contains(v)));
        points
    }

    fn check_pair(from: IntKind, to: IntKind, out_of_range: OutOfRange) {
        let conversion = IntConversion {
            from,
            to,
            out_of_range,
        };
        let ladder = ladder(from);
        let ends = endpoints(from);
        for &lo in &ends {
            for &hi in ends.iter().filter(|&&hi| hi >= lo) {
                let result = Interval::range(lo, hi).converted(conversion);
                for x in sample(lo, hi, &ladder) {
                    if out_of_range == OutOfRange::Traps && !to.contains(x) {
                        continue;
                    }
                    let converted = rust_as(x, to);
                    assert!(
                        Interval::constant(converted).le(result),
                        "{from:?} -> {to:?} {out_of_range:?}: {x} in [{lo}, {hi}] converts to \
                         {converted}, outside {result:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_converted_every_narrow_pair_contains_the_machine_result() {
        let narrow = [IntKind::I8, IntKind::U8, IntKind::I16, IntKind::U16];
        for from in narrow {
            for to in narrow {
                for out_of_range in [OutOfRange::Wraps, OutOfRange::Traps] {
                    check_pair(from, to, out_of_range);
                }
            }
        }
    }

    #[test]
    fn test_converted_every_wide_pair_contains_the_machine_result() {
        const NARROWEST_COVERED_ELSEWHERE: u32 = 16;
        for from in IntKind::ALL {
            for to in IntKind::ALL {
                let covered_by_narrow_test = from.bits() <= NARROWEST_COVERED_ELSEWHERE
                    && to.bits() <= NARROWEST_COVERED_ELSEWHERE;
                if covered_by_narrow_test {
                    continue;
                }
                for out_of_range in [OutOfRange::Wraps, OutOfRange::Traps] {
                    check_pair(from, to, out_of_range);
                }
            }
        }
    }

    fn wraps(from: IntKind, to: IntKind) -> IntConversion {
        IntConversion {
            from,
            to,
            out_of_range: OutOfRange::Wraps,
        }
    }

    #[test]
    fn test_converted_same_width_reinterpret_of_a_small_value_keeps_its_range() {
        let masked = Interval::range(0, 15);
        assert_eq!(
            masked.converted(wraps(IntKind::U32, IntKind::I32)),
            Interval::range(0, 15)
        );
    }

    #[test]
    fn test_converted_signed_widening_to_unsigned_reaches_the_top_of_the_target() {
        let result = Interval::range(-1, 5).converted(wraps(IntKind::I32, IntKind::U64));
        assert_ne!(result, Interval::range(-1, 5));
        assert!(result.meet(Interval::constant(i128::from(u64::MAX))) != Interval::Empty);
        assert!(Interval::range(0, 5).le(result));
    }

    #[test]
    fn test_converted_negative_only_operand_wraps_to_one_exact_range() {
        assert_eq!(
            Interval::range(-3, -1).converted(wraps(IntKind::I8, IntKind::U8)),
            Interval::range(253, 255)
        );
    }

    #[test]
    fn test_converted_truncation_that_fits_is_exact() {
        assert_eq!(
            Interval::range(-100, 100).converted(wraps(IntKind::I64, IntKind::I8)),
            Interval::range(-100, 100)
        );
    }

    #[test]
    fn test_converted_truncation_past_the_target_wraps_to_the_window() {
        assert_eq!(
            Interval::range(0, 300).converted(wraps(IntKind::I32, IntKind::U8)),
            Interval::of_kind(IntKind::U8)
        );
    }

    #[test]
    fn test_converted_trap_keeps_what_the_target_holds() {
        let checked = IntConversion {
            from: IntKind::I32,
            to: IntKind::I8,
            out_of_range: OutOfRange::Traps,
        };
        assert_eq!(
            Interval::range(-5, 1000).converted(checked),
            Interval::range(-5, 127)
        );
        assert_eq!(
            Interval::range(200, 1000).converted(checked),
            Interval::Empty
        );
    }

    /// Reddens when the operand is met with its source window instead of
    /// reduced into it: `[200, 210]` claimed for an `i8` meets that window as
    /// ⊥, and ⊥ would satisfy every bound downstream. The machine holds the
    /// same bits as `[-56, -46]`.
    #[test]
    fn test_converted_operand_past_its_source_window_is_reduced_not_emptied() {
        let widened = wraps(IntKind::I8, IntKind::I32);
        let reduced = Interval::range(200, 210).converted(widened);
        assert_eq!(reduced, Interval::range(-56, -46));
        let straddling = Interval::range(100, 300).converted(widened);
        assert_eq!(straddling, Interval::of_kind(IntKind::I8));
    }

    /// Two endpoints at the unbounded sentinel share a lap, so only the explicit
    /// refusal keeps a sentinel from being read as a finite value.
    #[test]
    fn test_wrapped_into_endpoint_at_the_unbounded_sentinel_is_refused() {
        let below = Interval::Range {
            lo: NEG_INF,
            hi: NEG_INF + 1,
        };
        assert_eq!(below.wrapped_into(IntKind::U8), None);
        let above = Interval::Range {
            lo: POS_INF - 1,
            hi: POS_INF,
        };
        assert_eq!(above.wrapped_into(IntKind::U8), None);
    }

    #[test]
    fn test_converted_empty_and_unbounded_operands_are_total() {
        let conversion = wraps(IntKind::I32, IntKind::U32);
        assert_eq!(Interval::empty().converted(conversion), Interval::Empty);
        assert_eq!(
            Interval::top().converted(conversion),
            Interval::of_kind(IntKind::U32)
        );
    }
}
