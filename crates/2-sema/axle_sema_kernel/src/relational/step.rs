//! The `x := x + delta` transfer for a **machine integer**, whose sum wraps.
//!
//! [`shifted_edges`](super::shifted_edges) reasons in unbounded integers, which
//! is exact for a count that cannot wrap and false for a fixed-width variable:
//! `u32 n = 0; n--` leaves `n == 4294967295`, not `-1`, and `i8 i = 127; i++`
//! leaves `-128`, not `128`. This module states the transfer once for a variable
//! of a given [`IntKind`], so a consumer never has to remember which edges a
//! wrap breaks.
//!
//! # Which edges survive
//!
//! Let `v = x + delta` and `x' = wrap(v)`. With `x` inside its window:
//!
//! * `delta > 0` ⟹ `v > min`, so the wrap only ever **subtracts** a multiple of
//!   the modulus: `x' ≤ v`. An edge with `x` as minuend (`x − y ≤ b`) therefore
//!   stays true shifted (`x' − y ≤ b + delta`), wrapped or not. An edge with `x`
//!   as subtrahend (`y − x ≤ b`) is true shifted only if `v ≤ max`.
//! * `delta < 0` ⟹ `v < max`, the wrap only ever **adds**: `x' ≥ v`. The edges
//!   with `x` as subtrahend survive; those with `x` as minuend need `v ≥ min`.
//!
//! "No wrap" is read off the state itself: the ceiling or floor of `x` that the
//! constraints prove against κ0. An unproven side is dropped, which only loosens.

use axle_common::IntKind;

use crate::interval::{sat_add, sat_sub, NEG_INF, POS_INF};
use crate::relational::{relax_from, row_bound, Dbc, DiffKey, MaxBound, SENTINEL_KEY};

/// The edges a self-referential assignment `key := key + delta` produces for a
/// variable of `kind`, read from the pre-update state and returned for the
/// caller to re-assert **after** forgetting `key`.
///
/// Keeps exactly the edges that are still true of the wrapped result (see the
/// module docs).
///
/// `max_hops` bounds the ceiling / floor proof only; a smaller budget drops
/// more edges and never keeps a false one.
///
/// A zero `delta` changes no value, so every edge naming `key` is returned
/// unshifted.
pub fn shifted_wrapping_edges(
    dbc: &Dbc,
    key: u32,
    delta: i128,
    kind: IntKind,
    max_hops: u32,
) -> Vec<(DiffKey, MaxBound)> {
    let keeps_minuend_side = delta >= 0 || no_wrap_below(dbc, key, delta, kind, max_hops);
    let keeps_subtrahend_side = delta <= 0 || no_wrap_above(dbc, key, delta, kind, max_hops);
    let mut out = Vec::new();
    for (dk, mb) in dbc.iter() {
        if dk.hi == key && dk.lo != key && keeps_minuend_side {
            out.push((
                *dk,
                MaxBound {
                    limit: sat_add(mb.limit, delta),
                },
            ));
        } else if dk.lo == key && dk.hi != key && keeps_subtrahend_side {
            out.push((
                *dk,
                MaxBound {
                    limit: sat_sub(mb.limit, delta),
                },
            ));
        }
    }
    out
}

/// Whether the state proves `key + delta ≤ kind.max()` — the ceiling of `key`
/// leaves room for the step. An unproven ceiling is "may wrap".
fn no_wrap_above(dbc: &Dbc, key: u32, delta: i128, kind: IntKind, max_hops: u32) -> bool {
    let Some(room) = kind.max().checked_sub(delta) else {
        return false;
    };
    let ceiling = row_bound(&relax_from(dbc, SENTINEL_KEY, max_hops), key);
    ceiling != POS_INF && ceiling != NEG_INF && ceiling <= room
}

/// Whether the state proves `key + delta ≥ kind.min()` — the floor of `key`
/// leaves room for the step. The floor is stated as `κ0 − key ≤ f`, so the
/// condition `key ≥ min − delta` reads `f ≤ delta − min`.
fn no_wrap_below(dbc: &Dbc, key: u32, delta: i128, kind: IntKind, max_hops: u32) -> bool {
    let Some(room) = delta.checked_sub(kind.min()) else {
        return false;
    };
    let floor_bound = row_bound(&relax_from(dbc, key, max_hops), SENTINEL_KEY);
    floor_bound != POS_INF && floor_bound != NEG_INF && floor_bound <= room
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOPS: u32 = 8;
    /// The stepped variable, the bound it is related to, and κ0.
    const X: u32 = 1;
    const Y: u32 = 2;

    fn edge(dbc: &mut Dbc, hi: u32, lo: u32, c: i128) {
        dbc.set(DiffKey::new(hi, lo), MaxBound { limit: c });
    }

    /// `lo ≤ x ≤ hi` against κ0.
    fn range(dbc: &mut Dbc, lo: i128, hi: i128) {
        edge(dbc, X, SENTINEL_KEY, hi);
        edge(dbc, SENTINEL_KEY, X, -lo);
    }

    fn minuend(out: &[(DiffKey, MaxBound)], other: u32) -> Option<i128> {
        out.iter()
            .find(|(k, _)| k.hi == X && k.lo == other)
            .map(|(_, b)| b.limit)
    }

    fn subtrahend(out: &[(DiffKey, MaxBound)], other: u32) -> Option<i128> {
        out.iter()
            .find(|(k, _)| k.lo == X && k.hi == other)
            .map(|(_, b)| b.limit)
    }

    /// A state holding `x − y ≤ -1` and `y − x ≤ 5` and a value range for `x`.
    fn related(lo: i128, hi: i128) -> Dbc {
        let mut d = Dbc::new();
        edge(&mut d, X, Y, -1);
        edge(&mut d, Y, X, 5);
        range(&mut d, lo, hi);
        d
    }

    #[test]
    fn test_step_across_i8_max_drops_the_edge_that_the_wrap_breaks() {
        // `i8 x = 127; x++` is -128: `y - x <= 5` shifted to `y - x' <= 4` is false.
        let d = related(127, 127);
        let out = shifted_wrapping_edges(&d, X, 1, IntKind::I8, HOPS);
        assert_eq!(subtrahend(&out, Y), None, "x' may be -128");
        assert_eq!(
            minuend(&out, Y),
            Some(0),
            "the wrap only lowers x, so the upper edge stays true"
        );
    }

    #[test]
    fn test_step_that_stays_inside_the_window_keeps_both_sides() {
        let d = related(0, 126);
        let out = shifted_wrapping_edges(&d, X, 1, IntKind::I8, HOPS);
        assert_eq!(minuend(&out, Y), Some(0));
        assert_eq!(subtrahend(&out, Y), Some(4));
    }

    #[test]
    fn test_step_to_exactly_the_maximum_is_not_a_wrap() {
        let d = related(0, 126);
        assert!(subtrahend(&shifted_wrapping_edges(&d, X, 1, IntKind::I8, HOPS), Y).is_some());
        let d = related(0, 127);
        assert!(subtrahend(&shifted_wrapping_edges(&d, X, 1, IntKind::I8, HOPS), Y).is_none());
    }

    #[test]
    fn test_unsigned_zero_decrement_drops_the_edge_the_wrap_breaks() {
        // `u32 n = 0; n--` is 4294967295, so `n - y <= -1` shifted to `-2` is false.
        for kind in [IntKind::U8, IntKind::U16, IntKind::U32, IntKind::U64] {
            let d = related(0, 0);
            let out = shifted_wrapping_edges(&d, X, -1, kind, HOPS);
            assert_eq!(minuend(&out, Y), None, "{kind:?}: n' may be max");
            assert_eq!(
                subtrahend(&out, Y),
                Some(6),
                "{kind:?}: the wrap only raises n, so the lower edge stays true"
            );
        }
    }

    #[test]
    fn test_decrement_with_a_proven_floor_keeps_both_sides() {
        for kind in [IntKind::U8, IntKind::U32, IntKind::I8, IntKind::I64] {
            let d = related(1, 5);
            let out = shifted_wrapping_edges(&d, X, -1, kind, HOPS);
            assert_eq!(minuend(&out, Y), Some(-2), "{kind:?}");
            assert_eq!(subtrahend(&out, Y), Some(6), "{kind:?}");
        }
    }

    #[test]
    fn test_signed_decrement_at_the_minimum_wraps_to_the_maximum() {
        for kind in [IntKind::I8, IntKind::I16, IntKind::I32, IntKind::I64] {
            let d = related(kind.min(), kind.min());
            let out = shifted_wrapping_edges(&d, X, -1, kind, HOPS);
            assert_eq!(minuend(&out, Y), None, "{kind:?}");
            let d = related(kind.min() + 1, kind.min() + 1);
            let out = shifted_wrapping_edges(&d, X, -1, kind, HOPS);
            assert_eq!(minuend(&out, Y), Some(-2), "{kind:?}");
        }
    }

    #[test]
    fn test_increment_at_the_maximum_of_every_kind_wraps() {
        for kind in IntKind::ALL {
            let d = related(kind.max(), kind.max());
            let out = shifted_wrapping_edges(&d, X, 1, kind, HOPS);
            assert_eq!(subtrahend(&out, Y), None, "{kind:?}");
            let d = related(kind.max() - 1, kind.max() - 1);
            let out = shifted_wrapping_edges(&d, X, 1, kind, HOPS);
            assert_eq!(subtrahend(&out, Y), Some(4), "{kind:?}");
        }
    }

    #[test]
    fn test_i64_max_plus_one_wraps_even_though_it_fits_the_bound_arithmetic() {
        let d = related(i64::MAX as i128, i64::MAX as i128);
        let out = shifted_wrapping_edges(&d, X, 1, IntKind::I64, HOPS);
        assert_eq!(subtrahend(&out, Y), None);
    }

    #[test]
    fn test_a_step_wider_than_the_window_never_keeps_the_unsafe_side() {
        // `u8 x; x += 300`: no state of x can prove the sum stays in 0..=255.
        let d = related(0, 0);
        let out = shifted_wrapping_edges(&d, X, 300, IntKind::U8, HOPS);
        assert_eq!(subtrahend(&out, Y), None);
        let out = shifted_wrapping_edges(&d, X, -300, IntKind::U8, HOPS);
        assert_eq!(minuend(&out, Y), None);
    }

    #[test]
    fn test_extreme_deltas_saturate_instead_of_overflowing() {
        let d = related(0, 0);
        for delta in [i128::MAX, i128::MIN, i128::MIN + 1] {
            for kind in IntKind::ALL {
                let _ = shifted_wrapping_edges(&d, X, delta, kind, HOPS);
            }
        }
        let out = shifted_wrapping_edges(&d, X, i128::MIN, IntKind::I64, HOPS);
        assert_eq!(minuend(&out, Y), None);
        let out = shifted_wrapping_edges(&d, X, i128::MAX, IntKind::I64, HOPS);
        assert_eq!(subtrahend(&out, Y), None);
    }

    #[test]
    fn test_a_zero_delta_returns_every_edge_unshifted_whatever_the_state() {
        let mut d = Dbc::new();
        edge(&mut d, X, Y, -1);
        edge(&mut d, Y, X, 5);
        for kind in IntKind::ALL {
            let out = shifted_wrapping_edges(&d, X, 0, kind, HOPS);
            assert_eq!(minuend(&out, Y), Some(-1), "{kind:?}");
            assert_eq!(subtrahend(&out, Y), Some(5), "{kind:?}");
        }
    }

    #[test]
    fn test_an_unproven_range_keeps_only_the_side_the_wrap_cannot_break() {
        let mut d = Dbc::new();
        edge(&mut d, X, Y, -1);
        edge(&mut d, Y, X, 5);
        let up = shifted_wrapping_edges(&d, X, 1, IntKind::I32, HOPS);
        assert_eq!((minuend(&up, Y), subtrahend(&up, Y)), (Some(0), None));
        let down = shifted_wrapping_edges(&d, X, -1, IntKind::I32, HOPS);
        assert_eq!((minuend(&down, Y), subtrahend(&down, Y)), (None, Some(6)));
    }

    #[test]
    fn test_the_ceiling_may_be_proven_through_another_variable() {
        // `x < y` and `y <= 100`: x's ceiling is 99, reached over two hops.
        let mut d = Dbc::new();
        edge(&mut d, X, Y, -1);
        edge(&mut d, Y, SENTINEL_KEY, 100);
        edge(&mut d, Y, X, 5);
        let out = shifted_wrapping_edges(&d, X, 1, IntKind::I8, HOPS);
        assert_eq!(subtrahend(&out, Y), Some(4));
        let starved = shifted_wrapping_edges(&d, X, 1, IntKind::I8, 1);
        assert_eq!(
            subtrahend(&starved, Y),
            None,
            "a starved budget proves less"
        );
    }

    #[test]
    fn test_edges_to_a_variable_of_another_width_follow_the_same_rule() {
        // x is a `u8`, y a 64-bit quantity far outside x's window.
        let mut d = Dbc::new();
        edge(&mut d, X, Y, 0);
        edge(&mut d, Y, X, 1_000_000);
        edge(&mut d, X, SENTINEL_KEY, 255);
        edge(&mut d, SENTINEL_KEY, X, 0);
        let out = shifted_wrapping_edges(&d, X, 1, IntKind::U8, HOPS);
        assert_eq!(minuend(&out, Y), Some(1));
        assert_eq!(subtrahend(&out, Y), None);
    }

    #[test]
    fn test_a_self_edge_and_unrelated_edges_are_never_returned() {
        let mut d = related(0, 5);
        d.set(DiffKey::new(X, X), MaxBound { limit: 0 });
        edge(&mut d, 7, 8, 1);
        let out = shifted_wrapping_edges(&d, X, 1, IntKind::I32, HOPS);
        assert!(out
            .iter()
            .all(|(k, _)| k.hi != k.lo && (k.hi == X || k.lo == X)));
    }

    #[test]
    fn test_step_into_a_bottom_edge_keeps_it_absorbing() {
        // `x − y ≤ −∞` is unsatisfiable; a finite step of `x` must leave it at ⊥.
        let mut d = Dbc::new();
        edge(&mut d, X, Y, NEG_INF);
        let out = shifted_wrapping_edges(&d, X, 1, IntKind::I32, HOPS);
        assert_eq!(minuend(&out, Y), Some(NEG_INF));
    }

    #[test]
    fn test_step_with_no_hop_budget_drops_the_side_that_needs_a_ceiling() {
        // The ceiling `x ≤ 5` is one edge from κ0, which a zero budget never reaches.
        let d = related(0, 5);
        let out = shifted_wrapping_edges(&d, X, 1, IntKind::I8, 0);
        assert_eq!(minuend(&out, Y), Some(0));
        assert_eq!(subtrahend(&out, Y), None);
    }

    #[test]
    fn test_step_over_a_bottom_ceiling_drops_the_side_that_needs_it() {
        // A ceiling of ⊥ proves nothing, so the side that needs it is dropped
        // rather than kept on the strength of a contradiction.
        let mut d = Dbc::new();
        edge(&mut d, X, Y, -1);
        edge(&mut d, Y, X, 5);
        edge(&mut d, X, SENTINEL_KEY, NEG_INF);
        let out = shifted_wrapping_edges(&d, X, 1, IntKind::I8, HOPS);
        assert_eq!(minuend(&out, Y), Some(0));
        assert_eq!(subtrahend(&out, Y), None);
    }

    /// Exhaustive agreement with the machine: for every value of an 8-bit
    /// variable, a step, and a relation to `y`, an edge the transfer keeps holds
    /// of the wrapped result.
    #[test]
    fn test_every_kept_edge_holds_of_the_wrapped_result_for_all_8_bit_values() {
        for kind in [IntKind::I8, IntKind::U8] {
            for delta in -300..=300i128 {
                for (lo, hi) in [(kind.min(), kind.max()), (kind.min(), 0), (0, kind.max())] {
                    let d = related(lo, hi);
                    let out = shifted_wrapping_edges(&d, X, delta, kind, HOPS);
                    for x in lo..=hi {
                        let wrapped = kind.wrap(x + delta);
                        // Every `y` the stated relation `x - y <= -1`, `y - x <= 5` admits.
                        for y in (x + 1)..=(x + 5) {
                            if let Some(b) = minuend(&out, Y) {
                                assert!(wrapped - y <= b, "{kind:?} x={x} d={delta} y={y}");
                            }
                            if let Some(b) = subtrahend(&out, Y) {
                                assert!(y - wrapped <= b, "{kind:?} x={x} d={delta} y={y}");
                            }
                        }
                    }
                }
            }
        }
    }
}
