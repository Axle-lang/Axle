//! The fact a bounds-checked access leaves behind it.
//!
//! An access guarded by `0 ≤ index < length` that falls through its guard has,
//! by that very fall-through, shown both halves. The guard is a trap on the
//! other path, so the state *after* the access may assume the two differences
//! without any branch having been written in the source: `κ0 − index ≤ 0` and
//! `index − length ≤ −1`.
//!
//! This module owns only the arithmetic of that statement. Whether an access
//! really carries a guard, and whether `index` and `length` are still the
//! values the guard compared when the state is read, are the caller's to decide:
//! the edges are returned for the caller to meet into the state at a point where
//! neither key has been written since the access — the same events that retire
//! any other relation naming them ([`forget_keys`](super::forget_keys), a
//! shifted write) retire these.

use crate::relational::{DiffKey, MaxBound, SENTINEL_KEY};

/// The two differences a guard `0 ≤ index < length` establishes once the access
/// behind it has executed without trapping: the floor `κ0 − index ≤ 0` and the
/// strict ceiling `index − length ≤ −1`.
///
/// `index_minus_length` is the difference `index − length` the guard compares,
/// so the two keys cannot be passed in the wrong order.
///
/// Empty when the pair names nothing a difference can state: an `index` that is
/// κ0 itself (a literal, not a tracked term) or an `index` equal to `length`
/// (`x − x ≤ −1` would be a self-edge, a contradiction planted in the store
/// instead of a relation).
///
/// A `length` of κ0 is legal and states a constant length of zero, which no
/// index satisfies — the pair of edges then closes a negative cycle, the
/// store's own way of saying the fall-through is unreachable.
#[must_use]
pub fn checked_access_edges(index_minus_length: DiffKey) -> Vec<(DiffKey, MaxBound)> {
    let DiffKey {
        hi: index,
        lo: length,
    } = index_minus_length;
    if index == SENTINEL_KEY || index == length {
        return Vec::new();
    }
    vec![
        (DiffKey::new(SENTINEL_KEY, index), MaxBound { limit: 0 }),
        (DiffKey::new(index, length), MaxBound { limit: -1 }),
    ]
}

#[cfg(test)]
mod tests {
    use axle_common::IntKind;

    use crate::interval::POS_INF;
    use crate::relational::{
        forget_keys, query_diff, query_diff_bound, shifted_wrapping_edges, tighten_all, Dbc,
        DiffBound,
    };

    use super::*;

    const HOPS: u32 = 8;
    const IDX: u32 = 1;
    const LEN: u32 = 2;
    const OTHER: u32 = 3;

    fn edge(dbc: &mut Dbc, hi: u32, lo: u32, c: i128) {
        dbc.set(DiffKey::new(hi, lo), MaxBound { limit: c });
    }

    fn after_access(dbc: &mut Dbc, index: u32, length: u32) {
        tighten_all(dbc, &checked_access_edges(DiffKey::new(index, length)));
    }

    /// The value a key stands for in the brute-force oracle; κ0 is zero.
    fn value_of(key: u32, index: i128, length: i128) -> i128 {
        match key {
            IDX => index,
            LEN => length,
            _ => 0,
        }
    }

    #[test]
    fn test_edges_state_the_floor_and_the_strict_ceiling() {
        assert_eq!(
            checked_access_edges(DiffKey::new(IDX, LEN)),
            vec![
                (DiffKey::new(SENTINEL_KEY, IDX), MaxBound { limit: 0 }),
                (DiffKey::new(IDX, LEN), MaxBound { limit: -1 }),
            ]
        );
    }

    #[test]
    fn test_edges_are_exactly_the_guard_for_every_small_index_and_length() {
        let edges = checked_access_edges(DiffKey::new(IDX, LEN));
        for index in -4..=8i128 {
            for length in -2..=8i128 {
                let holds = edges.iter().all(|(dk, bound)| {
                    let hi = value_of(dk.hi, index, length);
                    let lo = value_of(dk.lo, index, length);
                    hi - lo <= bound.limit
                });
                assert_eq!(
                    holds,
                    0 <= index && index < length,
                    "i={index} len={length}"
                );
            }
        }
    }

    #[test]
    fn test_static_length_bounds_the_index_by_the_constant() {
        let mut d = Dbc::new();
        edge(&mut d, LEN, SENTINEL_KEY, 10);
        edge(&mut d, SENTINEL_KEY, LEN, -10);
        after_access(&mut d, IDX, LEN);
        assert_eq!(query_diff(&d, IDX, SENTINEL_KEY, HOPS), 9, "index <= 9");
        assert_eq!(query_diff(&d, SENTINEL_KEY, IDX, HOPS), 0, "index >= 0");
    }

    #[test]
    fn test_dynamic_length_gives_a_strict_relation_without_a_constant() {
        let mut d = Dbc::new();
        after_access(&mut d, IDX, LEN);
        assert_eq!(query_diff(&d, IDX, LEN, HOPS), -1);
        assert_eq!(
            query_diff(&d, IDX, SENTINEL_KEY, HOPS),
            POS_INF,
            "no constant ceiling is invented"
        );
    }

    #[test]
    fn test_a_counter_bounded_by_the_checked_index_is_below_the_length() {
        // `while (other < index)` after `a[index]` succeeded.
        let mut d = Dbc::new();
        edge(&mut d, OTHER, IDX, -1);
        after_access(&mut d, IDX, LEN);
        assert_eq!(query_diff(&d, OTHER, LEN, HOPS), -2);
    }

    #[test]
    fn test_an_index_already_bounded_more_tightly_keeps_its_bound() {
        let mut d = Dbc::new();
        edge(&mut d, IDX, LEN, -5);
        after_access(&mut d, IDX, LEN);
        assert_eq!(query_diff(&d, IDX, LEN, HOPS), -5);
    }

    #[test]
    fn test_a_second_access_through_the_same_pair_changes_nothing() {
        let mut once = Dbc::new();
        after_access(&mut once, IDX, LEN);
        let mut twice = once.clone();
        after_access(&mut twice, IDX, LEN);
        assert!(once == twice);
    }

    #[test]
    fn test_a_second_access_through_another_index_adds_its_own_relation() {
        let mut d = Dbc::new();
        after_access(&mut d, IDX, LEN);
        after_access(&mut d, OTHER, LEN);
        assert_eq!(query_diff(&d, IDX, LEN, HOPS), -1);
        assert_eq!(query_diff(&d, OTHER, LEN, HOPS), -1);
    }

    #[test]
    fn test_writing_the_length_retires_the_ceiling() {
        let mut d = Dbc::new();
        after_access(&mut d, IDX, LEN);
        forget_keys(&mut d, &[LEN]);
        assert_eq!(query_diff(&d, IDX, LEN, HOPS), POS_INF);
        assert_eq!(
            query_diff(&d, SENTINEL_KEY, IDX, HOPS),
            0,
            "the floor names only the index"
        );
    }

    #[test]
    fn test_writing_the_index_retires_both_halves() {
        let mut d = Dbc::new();
        after_access(&mut d, IDX, LEN);
        forget_keys(&mut d, &[IDX]);
        assert_eq!(query_diff(&d, IDX, LEN, HOPS), POS_INF);
        assert_eq!(query_diff(&d, SENTINEL_KEY, IDX, HOPS), POS_INF);
    }

    #[test]
    fn test_a_counter_step_after_the_access_leaves_the_non_strict_ceiling() {
        // `a[n] = v; n = n + 1;` turns `n < len` into `n <= len` at every width,
        // because an upward step only ever lowers a wrapped result.
        for kind in IntKind::ALL {
            let mut d = Dbc::new();
            after_access(&mut d, IDX, LEN);
            let shifted = shifted_wrapping_edges(&d, IDX, 1, kind, HOPS);
            forget_keys(&mut d, &[IDX]);
            tighten_all(&mut d, &shifted);
            assert_eq!(query_diff(&d, IDX, LEN, HOPS), 0, "{kind:?}");
        }
    }

    #[test]
    fn test_a_step_wider_than_one_widens_the_ceiling_by_exactly_the_step() {
        let mut d = Dbc::new();
        after_access(&mut d, IDX, LEN);
        let shifted = shifted_wrapping_edges(&d, IDX, 1500, IntKind::I64, HOPS);
        forget_keys(&mut d, &[IDX]);
        tighten_all(&mut d, &shifted);
        assert_eq!(
            query_diff(&d, IDX, LEN, HOPS),
            1499,
            "n + 1500 <= len + 1499"
        );
    }

    #[test]
    fn test_the_non_strict_ceiling_is_stable_across_repeated_access_and_step() {
        // The loop-header shape: each round re-establishes `n < len`, steps, and
        // lands on the same `n <= len`, so the header bound stops moving.
        let mut d = Dbc::new();
        edge(&mut d, IDX, LEN, 0);
        for _ in 0..4 {
            after_access(&mut d, IDX, LEN);
            let shifted = shifted_wrapping_edges(&d, IDX, 1, IntKind::I64, HOPS);
            forget_keys(&mut d, &[IDX]);
            tighten_all(&mut d, &shifted);
            assert_eq!(query_diff(&d, IDX, LEN, HOPS), 0);
        }
    }

    #[test]
    fn test_an_index_that_is_the_length_key_states_nothing() {
        assert!(checked_access_edges(DiffKey::new(LEN, LEN)).is_empty());
    }

    #[test]
    fn test_an_index_that_is_the_zero_key_states_nothing() {
        assert!(checked_access_edges(DiffKey::new(SENTINEL_KEY, LEN)).is_empty());
    }

    #[test]
    fn test_a_constant_zero_length_makes_the_fall_through_infeasible() {
        let mut d = Dbc::new();
        after_access(&mut d, IDX, SENTINEL_KEY);
        assert_eq!(
            query_diff_bound(&d, IDX, SENTINEL_KEY, HOPS),
            DiffBound::Infeasible
        );
    }

    #[test]
    fn test_a_length_known_to_be_empty_makes_the_fall_through_infeasible() {
        let mut d = Dbc::new();
        edge(&mut d, LEN, SENTINEL_KEY, 0);
        after_access(&mut d, IDX, LEN);
        assert_eq!(
            query_diff_bound(&d, IDX, SENTINEL_KEY, HOPS),
            DiffBound::Infeasible
        );
    }

    #[test]
    fn test_a_length_known_negative_makes_the_fall_through_infeasible() {
        // No index satisfies `0 ≤ i < −3`, so the fall-through closes a negative
        // cycle through κ0.
        let mut d = Dbc::new();
        edge(&mut d, LEN, SENTINEL_KEY, -3);
        after_access(&mut d, IDX, LEN);
        assert_eq!(
            query_diff_bound(&d, IDX, SENTINEL_KEY, HOPS),
            DiffBound::Infeasible
        );
    }

    #[test]
    fn test_reaccessing_after_a_write_to_the_index_restores_the_pair() {
        let mut d = Dbc::new();
        after_access(&mut d, IDX, LEN);
        forget_keys(&mut d, &[IDX]);
        after_access(&mut d, IDX, LEN);
        assert_eq!(query_diff(&d, IDX, LEN, HOPS), -1);
    }
}
