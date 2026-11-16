//! The index span a loop nest covers, and when one check before the nest is the
//! same as a guard on every access.
//!
//! An access group is a set of indices `base + o + Σ stride_l · j_l`, one per
//! literal offset `o` in the window `[lo, hi]`, where `j_l ∈ [0, T_l)` counts the
//! iterations of level `l` and `base` is the machine value of the group's
//! reference index on the first iteration. Over the whole nest the group
//! reaches
//!
//! ```text
//!   min = base + lo + Σ_{stride<0} stride · (T_l − 1)
//!   max = base + hi + Σ_{stride>0} stride · (T_l − 1)
//! ```
//!
//! (`covered_range`, the oracle the exhaustive tests check the precheck
//! against). A precheck that traps unless `0 ≤ min` and `max + extent ≤ len`
//! replaces every per-access guard — provided each formed index *is* its true
//! value.
//!
//! # Wrapping arithmetic
//!
//! The accesses compute their index in machine arithmetic that wraps at `bits`
//! (two's complement). Because `+`, `−` and a literal `·` are ring operations,
//! the index formed on iteration `j` equals the true value
//! `u_j = base + o + Σ stride_l · j_l` **modulo `2^bits`**, whichever
//! intermediate sum overflowed. Let `L = 2^(bits−1)`:
//!
//! - If every `u_j` lies in `[0, L)`, each formed index equals its true value.
//!   So a precheck that also traps unless `max + 1 ≤ L` makes the guards
//!   removable: every formed index is the checked one.
//! - If the precheck fails, the program would have trapped anyway, provided
//!   [`wrap_exact_limit`]'s conditions hold. Walk the iterations in order and
//!   take the first `u_j` outside `[0, min(len, L))`. Step its deepest non-zero
//!   iteration counter back by one: that iteration ran earlier, so its value is
//!   in `[0, L)`, and the two differ by one stride, `|stride| ≤ L`. So `u_j` is
//!   in `[−L, 0) ∪ [L, 2L) ∪ [len, L)`, which reads either as a negative index
//!   or as one past the length — a trap the guard would have raised. The first
//!   iteration has no predecessor. There `base ∈ [−L, L)` (a machine value of
//!   the width) and `0 ≤ o ≤ L` put `u_0` in `[−L, 2L)`: the same cases.
//!
//! Which traps the caller may lift, and which accesses belong to one group, are
//! the caller's policy; this module states only the arithmetic, and the tests
//! below check the argument exhaustively on small widths.

use axle_common::span_width::SpanWidth;

/// The deepest nest one precheck spans.
pub const MAX_DEPTH: usize = 4;

/// The largest stride, in elements per iteration, a precheck admits.
pub const STRIDE_BOUND: i128 = 1 << 32;

/// The widest window, in elements, a precheck admits.
pub const WINDOW_BOUND: i128 = 1 << 32;

/// Why a group's span cannot be prechecked as exact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanRefusal {
    /// The width is not one this argument covers (`2 ≤ bits ≤ 64`).
    Width,
    /// The nest is deeper than [`MAX_DEPTH`].
    Depth,
    /// A stride or the window is past [`STRIDE_BOUND`] / [`WINDOW_BOUND`].
    Bound,
    /// The window starts below the reference index, or ends before it starts.
    Window,
    /// A window reaches further than `L` past the reference index.
    WindowPastLimit,
    /// One iteration moves the index by more than `L`.
    StridePastLimit,
}

/// One level of the nest as the span formula reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpanLevel {
    /// Index change per iteration of this level.
    pub stride: i128,
    /// Iterations this level runs, `T ≥ 0`.
    pub trips: i128,
}

/// `L = 2^(bits−1)` when a group of this shape is exact under a precheck that
/// also bounds its ceiling by `L`, else the refusal.
pub fn wrap_exact_limit(
    bits: u32,
    strides: impl IntoIterator<Item = i128>,
    window: (i128, i128),
) -> Result<i128, SpanRefusal> {
    if !(2..=64).contains(&bits) {
        return Err(SpanRefusal::Width);
    }
    let limit = 1i128 << (bits - 1);
    let (lo, hi) = window;
    if lo < 0 || hi < lo {
        return Err(SpanRefusal::Window);
    }
    if hi > limit {
        return Err(SpanRefusal::WindowPastLimit);
    }
    if strides
        .into_iter()
        .any(|s| s.unsigned_abs() > limit.unsigned_abs())
    {
        return Err(SpanRefusal::StridePastLimit);
    }
    Ok(limit)
}

/// Admit a group for a precheck formed in `i128`, or refuse it.
///
/// `width` is the bits the index is computed in when it is computed at all —
/// `None` for an index that is an exact integer (an induction, a place), which
/// forms the value it denotes and needs no ceiling. The answer is the ceiling
/// the precheck must also hold the maximum under: `Some(L)` for a width below
/// 64 bits, `None` when the length check already implies it (a length is at
/// most `2^63 − 1`) or the index is exact.
///
/// The three bounds keep the span's own arithmetic exact: every operand the
/// precheck adds is at most 64 bits, each of at most [`MAX_DEPTH`] products is
/// a stride below `2^32` times an iteration count below `2^64`, so no sum
/// leaves `i128`.
pub fn admit(
    width: Option<u32>,
    strides: &[i128],
    window: (i128, i128),
) -> Result<Option<i128>, SpanRefusal> {
    if strides.len() > MAX_DEPTH {
        return Err(SpanRefusal::Depth);
    }
    let (lo, hi) = window;
    if lo < 0 || hi < lo {
        return Err(SpanRefusal::Window);
    }
    if hi > WINDOW_BOUND
        || strides
            .iter()
            .any(|s| s.unsigned_abs() > STRIDE_BOUND.unsigned_abs())
    {
        return Err(SpanRefusal::Bound);
    }
    let Some(bits) = width else {
        return Ok(None);
    };
    let limit = wrap_exact_limit(bits, strides.iter().copied(), window)?;
    Ok((bits < 64).then_some(limit))
}

/// The narrowest width a precheck's span arithmetic holds exactly, for a
/// group whose operands — the base and every level's first value and limit —
/// are at most `operand_bits` wide.
///
/// Each value the precheck forms is bounded by its operands: `|v| < 2^b` for
/// an operand of `b` bits read by its own signedness, a level's last iteration
/// number below `2^(b+1)`, its reach below that times `|stride|`, and the span
/// below `2^b + max(|lo|, |hi|) + Σ reach`; the checks then add `extent` or 1.
/// When that bound stays under `2^63` every sum is its integer in 64 bits;
/// otherwise the span is formed in 128, which [`admit`]'s bounds keep exact.
pub fn span_width(
    operand_bits: u32,
    strides: &[i128],
    window: (i128, i128),
    extent: u32,
) -> SpanWidth {
    if operand_bits >= 62 {
        return SpanWidth::Bits128;
    }
    let operand = 1i128 << operand_bits;
    let reach_per_stride = operand << 1;
    let bound = strides
        .iter()
        .try_fold(operand, |acc, s| {
            acc.checked_add(reach_per_stride.checked_mul(i128::try_from(s.unsigned_abs()).ok()?)?)
        })
        .and_then(|acc| {
            let reach = window.0.unsigned_abs().max(window.1.unsigned_abs());
            acc.checked_add(i128::try_from(reach).ok()?)
        })
        .and_then(|acc| acc.checked_add(i128::from(extent) + 1));
    match bound {
        Some(b) if b < (1i128 << 63) => SpanWidth::Bits64,
        Some(_) | None => SpanWidth::Bits128,
    }
}

/// `(min, max)` of the group over the nest, or `None` when some level runs no
/// iteration (the group forms no index) or the arithmetic leaves `i128`.
///
/// The tests' oracle for the precheck the emitted code forms; no pass needs the
/// range itself.
#[cfg(test)]
pub(crate) fn covered_range(
    base: i128,
    levels: &[SpanLevel],
    window: (i128, i128),
) -> Option<(i128, i128)> {
    let mut min = base.checked_add(window.0)?;
    let mut max = base.checked_add(window.1)?;
    for level in levels {
        if level.trips <= 0 {
            return None;
        }
        let reach = level.stride.checked_mul(level.trips - 1)?;
        if reach < 0 {
            min = min.checked_add(reach)?;
        } else {
            max = max.checked_add(reach)?;
        }
    }
    Some((min, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 32-bit index with the strides and window real loops use fits 64 bits;
    /// a 64-bit operand, or strides whose reach passes `2^63`, does not.
    #[test]
    fn test_span_width_narrow_operands_fit_64_and_wide_ones_do_not() {
        assert_eq!(span_width(32, &[1, 3, 64], (0, 2), 1), SpanWidth::Bits64);
        assert_eq!(span_width(64, &[1], (0, 0), 1), SpanWidth::Bits128);
        assert_eq!(span_width(32, &[1 << 30], (0, 0), 1), SpanWidth::Bits128);
    }

    /// The boundary itself: the largest single stride a 32-bit operand keeps
    /// under `2^63`, and the next one up.
    #[test]
    fn test_span_width_boundary_is_the_first_stride_past_two_to_the_63() {
        let operand = 1i128 << 32;
        let largest = ((1i128 << 63) - operand - 2) / (operand << 1);
        assert_eq!(span_width(32, &[largest], (0, 0), 0), SpanWidth::Bits64);
        assert_eq!(
            span_width(32, &[largest + 1], (0, 0), 0),
            SpanWidth::Bits128
        );
    }

    /// The machine value of `v` at `bits`, two's complement.
    fn wrap(v: i128, bits: u32) -> i128 {
        let modulus = 1i128 << bits;
        let r = v.rem_euclid(modulus);
        if r >= modulus / 2 {
            r - modulus
        } else {
            r
        }
    }

    /// Runs the nest the way the program does: `true` when some access traps.
    fn original_traps(
        base: i128,
        levels: &[SpanLevel],
        offsets: &[i128],
        len: i128,
        bits: u32,
    ) -> bool {
        let mut counters = vec![0i128; levels.len()];
        if levels.iter().any(|l| l.trips <= 0) {
            return false;
        }
        loop {
            for &o in offsets {
                let truth = base
                    + o
                    + levels
                        .iter()
                        .zip(&counters)
                        .map(|(l, j)| l.stride * j)
                        .sum::<i128>();
                let formed = wrap(truth, bits);
                if formed < 0 || formed >= len {
                    return true;
                }
            }
            // Lexicographic advance, innermost level last.
            let mut d = levels.len();
            loop {
                if d == 0 {
                    return false;
                }
                d -= 1;
                counters[d] += 1;
                if counters[d] < levels[d].trips {
                    break;
                }
                counters[d] = 0;
            }
        }
    }

    /// Every formed index equals its true value.
    fn all_exact(base: i128, levels: &[SpanLevel], offsets: &[i128], bits: u32) -> bool {
        let mut counters = vec![0i128; levels.len()];
        loop {
            for &o in offsets {
                let truth = base
                    + o
                    + levels
                        .iter()
                        .zip(&counters)
                        .map(|(l, j)| l.stride * j)
                        .sum::<i128>();
                if wrap(truth, bits) != truth {
                    return false;
                }
            }
            let mut d = levels.len();
            loop {
                if d == 0 {
                    return true;
                }
                d -= 1;
                counters[d] += 1;
                if counters[d] < levels[d].trips {
                    break;
                }
                counters[d] = 0;
            }
        }
    }

    /// Exhaustive on a 4-bit width: a passing precheck means every access is in
    /// bounds and exact, a failing one means the original traps.
    #[test]
    fn test_span_precheck_neither_invents_nor_loses_a_trap_at_four_bits() {
        let bits = 4;
        let limit = 1i128 << (bits - 1);
        let mut cases = 0u32;
        for base in -limit..limit {
            for s0 in -limit..=limit {
                for s1 in [-limit, -3, -1, 0, 2, limit] {
                    for t0 in 1..4 {
                        for t1 in 1..3 {
                            for hi in 0..=3 {
                                if wrap_exact_limit(bits, [s0, s1], (0, hi)).is_err() {
                                    continue;
                                }
                                let levels = [
                                    SpanLevel {
                                        stride: s0,
                                        trips: t0,
                                    },
                                    SpanLevel {
                                        stride: s1,
                                        trips: t1,
                                    },
                                ];
                                let offsets = [0, hi];
                                for len in 0..=2 * limit {
                                    let (min, max) = covered_range(base, &levels, (0, hi))
                                        .expect("non-empty nest");
                                    let passes = min >= 0 && max < len && max < limit;
                                    let traps = original_traps(base, &levels, &offsets, len, bits);
                                    if passes {
                                        assert!(!traps, "passing precheck over a trapping nest");
                                        assert!(all_exact(base, &levels, &offsets, bits));
                                    } else {
                                        assert!(traps, "precheck invents a trap: base {base} s {s0},{s1} t {t0},{t1} hi {hi} len {len}");
                                    }
                                    cases += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(cases > 10_000, "the sweep must cover the space: {cases}");
    }

    /// The condition the proof needs is the one that fails without it: a stride
    /// past `L` jumps a wrapped index back into range.
    #[test]
    fn test_span_stride_past_the_limit_is_refused() {
        assert_eq!(
            wrap_exact_limit(4, [9], (0, 0)),
            Err(SpanRefusal::StridePastLimit)
        );
        assert_eq!(
            wrap_exact_limit(4, [8], (0, 9)),
            Err(SpanRefusal::WindowPastLimit)
        );
        assert_eq!(wrap_exact_limit(4, [1], (-1, 0)), Err(SpanRefusal::Window));
        assert_eq!(wrap_exact_limit(4, [8], (0, 8)), Ok(8));
    }

    #[test]
    fn test_admit_exact_index_needs_no_ceiling_and_narrow_one_does() {
        assert_eq!(admit(None, &[1, 64], (0, 2)), Ok(None));
        assert_eq!(admit(Some(32), &[3], (0, 2)), Ok(Some(1 << 31)));
        assert_eq!(admit(Some(64), &[3], (0, 2)), Ok(None));
    }

    #[test]
    fn test_admit_past_the_bounds_is_refused() {
        assert_eq!(admit(None, &[1; 5], (0, 0)), Err(SpanRefusal::Depth));
        assert_eq!(
            admit(None, &[STRIDE_BOUND + 1], (0, 0)),
            Err(SpanRefusal::Bound)
        );
        assert_eq!(
            admit(None, &[1], (0, WINDOW_BOUND + 1)),
            Err(SpanRefusal::Bound)
        );
        assert_eq!(
            admit(Some(8), &[200], (0, 0)),
            Err(SpanRefusal::StridePastLimit)
        );
    }

    #[test]
    fn test_covered_range_empty_level_forms_no_index() {
        assert_eq!(
            covered_range(
                0,
                &[SpanLevel {
                    stride: 1,
                    trips: 0
                }],
                (0, 0)
            ),
            None
        );
        assert_eq!(
            covered_range(
                5,
                &[SpanLevel {
                    stride: -2,
                    trips: 3
                }],
                (0, 1)
            ),
            Some((1, 6))
        );
    }

    const NO_STRIDES: [i128; 0] = [];
    const NO_LEVELS: [SpanLevel; 0] = [];
    const OPERAND_BITS: u32 = 61;
    const TWO_TO_THE_63: i128 = 1i128 << 63;

    #[test]
    fn test_wrap_exact_limit_width_outside_two_to_sixty_four_is_refused() {
        assert_eq!(
            wrap_exact_limit(0, NO_STRIDES, (0, 0)),
            Err(SpanRefusal::Width)
        );
        assert_eq!(
            wrap_exact_limit(1, NO_STRIDES, (0, 0)),
            Err(SpanRefusal::Width)
        );
        assert_eq!(
            wrap_exact_limit(65, NO_STRIDES, (0, 0)),
            Err(SpanRefusal::Width)
        );
    }

    #[test]
    fn test_wrap_exact_limit_is_two_to_the_width_minus_one_at_both_ends() {
        assert_eq!(wrap_exact_limit(2, NO_STRIDES, (0, 0)), Ok(2));
        assert_eq!(wrap_exact_limit(64, NO_STRIDES, (0, 0)), Ok(TWO_TO_THE_63));
    }

    #[test]
    fn test_wrap_exact_limit_admits_a_stride_of_exactly_the_limit_in_either_direction() {
        assert_eq!(wrap_exact_limit(4, [-8], (0, 0)), Ok(8));
        assert_eq!(wrap_exact_limit(4, [8], (0, 0)), Ok(8));
    }

    #[test]
    fn test_wrap_exact_limit_refuses_the_most_negative_stride_without_overflow() {
        assert_eq!(
            wrap_exact_limit(64, [i128::MIN], (0, 0)),
            Err(SpanRefusal::StridePastLimit)
        );
    }

    #[test]
    fn test_wrap_exact_limit_inverted_window_is_refused_inside_the_limit() {
        assert_eq!(
            wrap_exact_limit(4, NO_STRIDES, (5, 2)),
            Err(SpanRefusal::Window)
        );
    }

    #[test]
    fn test_admit_a_one_bit_index_is_refused_as_a_width() {
        assert_eq!(admit(Some(1), &[1], (0, 0)), Err(SpanRefusal::Width));
    }

    #[test]
    fn test_admit_a_window_of_exactly_the_window_bound_is_admitted() {
        assert_eq!(admit(None, &NO_STRIDES, (0, WINDOW_BOUND)), Ok(None));
    }

    #[test]
    fn test_admit_a_stride_at_the_stride_bound_is_admitted_in_both_directions() {
        assert_eq!(admit(None, &[STRIDE_BOUND], (0, 0)), Ok(None));
        assert_eq!(admit(None, &[-STRIDE_BOUND], (0, 0)), Ok(None));
    }

    #[test]
    fn test_admit_a_nest_of_exactly_the_depth_cap_is_admitted() {
        assert_eq!(admit(None, &[1; MAX_DEPTH], (0, 0)), Ok(None));
    }

    #[test]
    fn test_span_width_counts_the_extent_and_the_check_in_its_sum() {
        let reach = TWO_TO_THE_63 - (1i128 << OPERAND_BITS) - 2;
        assert_eq!(
            span_width(OPERAND_BITS, &NO_STRIDES, (0, reach), 0),
            SpanWidth::Bits64
        );
        assert_eq!(
            span_width(OPERAND_BITS, &NO_STRIDES, (0, reach + 1), 0),
            SpanWidth::Bits128
        );
    }

    #[test]
    fn test_span_width_reads_the_larger_window_endpoint_by_magnitude() {
        let reach = TWO_TO_THE_63 - (1i128 << OPERAND_BITS) - 2;
        assert_eq!(
            span_width(OPERAND_BITS, &NO_STRIDES, (-reach, 0), 0),
            SpanWidth::Bits64
        );
        assert_eq!(
            span_width(OPERAND_BITS, &NO_STRIDES, (-(reach + 1), 0), 0),
            SpanWidth::Bits128
        );
    }

    #[test]
    fn test_span_width_a_stride_of_i128_min_is_wide_without_overflowing() {
        assert_eq!(span_width(8, &[i128::MIN], (0, 0), 0), SpanWidth::Bits128);
    }

    #[test]
    fn test_covered_range_past_i128_is_none_not_a_wrapped_span() {
        assert_eq!(covered_range(i128::MAX, &NO_LEVELS, (0, 1)), None);
    }

    #[test]
    fn test_covered_range_negative_reach_lowers_the_minimum_and_positive_raises_the_maximum() {
        let levels = [
            SpanLevel {
                stride: -3,
                trips: 4,
            },
            SpanLevel {
                stride: 2,
                trips: 5,
            },
        ];
        assert_eq!(covered_range(10, &levels, (0, 1)), Some((1, 19)));
    }

    #[test]
    fn test_covered_range_a_single_trip_level_adds_no_reach() {
        let once = [SpanLevel {
            stride: -7,
            trips: 1,
        }];
        assert_eq!(covered_range(4, &once, (0, 2)), Some((4, 6)));
    }

    #[test]
    fn test_covered_range_a_negative_trip_count_forms_no_index() {
        let backwards = [SpanLevel {
            stride: 1,
            trips: -1,
        }];
        assert_eq!(covered_range(0, &backwards, (0, 0)), None);
    }
}
