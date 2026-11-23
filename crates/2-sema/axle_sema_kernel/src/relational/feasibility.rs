//! Whether a [`Dbc`] describes any execution at all.
//!
//! A set of difference constraints is unsatisfiable exactly when its graph holds
//! a cycle of negative total weight (`x − x ≤ c < 0`), or a bound at ⊥. A state in
//! that condition entails every bound, so a must-analysis carrying it as facts
//! lets a transient, arbitrarily tight bound leak into the merges downstream —
//! the exact meaning of such a state is *unreachable*, which the caller can only
//! say if it can ask.
//!
//! The test is the one witness [`super::query_diff_bound`] already reads off a
//! row: a walk from κ0 back to κ0 of negative weight, or a distance at ⊥. It is
//! **exact** (it never fires on a satisfiable store) and **incomplete** (a
//! negative cycle the walk from κ0 does not reach, or does not close within the
//! hop budget, goes unseen). Incomplete only ever means "treated as reachable",
//! which keeps checks.

use crate::interval::NEG_INF;
use crate::relational::{relax_from, row_bound, Dbc, SENTINEL_KEY};

impl Dbc {
    /// `true` when the store provably contradicts itself: an edge at ⊥, or a walk
    /// of at most `max_hops` edges from κ0 back to κ0 with negative total weight.
    ///
    /// Weights add saturating, so an infinite edge never closes a cycle, and a
    /// zero-weight cycle (`x ≤ y ∧ y ≤ x`, an equality) stays satisfiable.
    #[must_use]
    pub fn is_unsatisfiable(&self, max_hops: u32) -> bool {
        if self.iter().any(|(_, bound)| bound.limit == NEG_INF) {
            return true;
        }
        let row = relax_from(self, SENTINEL_KEY, max_hops);
        row.reaches_bottom() || row_bound(&row, SENTINEL_KEY) < 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interval::POS_INF;
    use crate::relational::{tighten_all, DiffKey, MaxBound};

    const HOPS: u32 = 16;

    fn dbc(edges: &[(u32, u32, i128)]) -> Dbc {
        let mut d = Dbc::new();
        for &(hi, lo, c) in edges {
            d.set(DiffKey::new(hi, lo), MaxBound { limit: c });
        }
        d
    }

    #[test]
    fn test_is_unsatisfiable_of_an_empty_store_is_false() {
        assert!(!Dbc::new().is_unsatisfiable(HOPS));
    }

    #[test]
    fn test_is_unsatisfiable_of_a_consistent_chain_is_false() {
        // 0 <= t <= 4999 and n <= t: a plain satisfiable system.
        let d = dbc(&[(1, 0, 4999), (0, 1, 0), (2, 1, 0)]);
        assert!(!d.is_unsatisfiable(HOPS));
    }

    #[test]
    fn test_is_unsatisfiable_detects_a_two_cycle_with_negative_total() {
        // t - k0 <= -1 and k0 - t <= 0  =>  k0 - k0 <= -1.
        let d = dbc(&[(1, 0, -1), (0, 1, 0)]);
        assert!(d.is_unsatisfiable(HOPS));
    }

    #[test]
    fn test_is_unsatisfiable_detects_the_loop_exit_shape() {
        // t >= 5000 (k0 - t <= -5000) against a still-climbing ceiling t <= 4999.
        let d = dbc(&[(0, 1, -5000), (1, 0, 4999)]);
        assert!(d.is_unsatisfiable(HOPS));
        let relaxed = dbc(&[(0, 1, -5000), (1, 0, 5000)]);
        assert!(!relaxed.is_unsatisfiable(HOPS), "equality is satisfiable");
    }

    #[test]
    fn test_is_unsatisfiable_detects_a_longer_negative_cycle() {
        // k0 -> a -> b -> c -> k0 with total -1.
        let d = dbc(&[(1, 0, 0), (2, 1, 0), (3, 2, 0), (0, 3, -1)]);
        assert!(d.is_unsatisfiable(HOPS));
        assert!(
            !d.is_unsatisfiable(3),
            "a cycle longer than the budget is not seen, and is treated as reachable"
        );
    }

    #[test]
    fn test_is_unsatisfiable_keeps_a_zero_weight_cycle_satisfiable() {
        let d = dbc(&[(1, 0, 0), (2, 1, 0), (0, 2, 0)]);
        assert!(!d.is_unsatisfiable(HOPS));
    }

    #[test]
    fn test_is_unsatisfiable_ignores_infinite_edges() {
        let d = dbc(&[(1, 0, POS_INF), (0, 1, -5)]);
        assert!(!d.is_unsatisfiable(HOPS));
    }

    #[test]
    fn test_is_unsatisfiable_reads_a_bottom_edge_anywhere() {
        let d = dbc(&[(7, 8, NEG_INF)]);
        assert!(d.is_unsatisfiable(HOPS));
    }

    #[test]
    fn test_is_unsatisfiable_sees_a_cycle_closed_by_tightening() {
        let mut d = dbc(&[(1, 0, 10), (0, 1, -3)]);
        assert!(!d.is_unsatisfiable(HOPS));
        tighten_all(&mut d, &[(DiffKey::new(1, 0), MaxBound { limit: 2 })]);
        assert!(d.is_unsatisfiable(HOPS), "t <= 2 and t >= 3");
    }

    #[test]
    fn test_is_unsatisfiable_ignores_a_negative_cycle_off_the_sentinel() {
        // Documented incompleteness: reachable-from-k0 only.
        let d = dbc(&[(2, 1, -1), (1, 2, 0)]);
        assert!(!d.is_unsatisfiable(HOPS));
    }

    #[test]
    fn test_is_unsatisfiable_needs_two_rounds_to_close_a_two_cycle() {
        // `t − k0 ≤ −1 ∧ k0 − t ≤ 0` closes over two edges, so one round cannot see
        // the contradiction and the budget decides the answer.
        let d = dbc(&[(1, 0, -1), (0, 1, 0)]);
        assert!(!d.is_unsatisfiable(1));
        assert!(d.is_unsatisfiable(2));
    }

    #[test]
    fn test_is_unsatisfiable_with_no_rounds_sees_a_bottom_edge_but_no_cycle() {
        // A ⊥ edge is read off the store, so no walk is needed. A cycle needs the
        // walk, and with no rounds it is treated as reachable.
        assert!(dbc(&[(7, 8, NEG_INF)]).is_unsatisfiable(0));
        assert!(!dbc(&[(1, 0, -1), (0, 1, 0)]).is_unsatisfiable(0));
    }

    #[test]
    fn test_is_unsatisfiable_of_a_self_loop_on_the_zero_key() {
        // `κ0 − κ0 ≤ −1` reads `0 < 0`; the zero self-loop is the satisfiable equality.
        assert!(dbc(&[(0, 0, -1)]).is_unsatisfiable(HOPS));
        assert!(!dbc(&[(0, 0, 0)]).is_unsatisfiable(HOPS));
    }

    #[test]
    fn test_is_unsatisfiable_compares_the_cycle_total_against_zero() {
        // Both cycles carry a +3 and a back-edge; their totals are +1 and −1.
        assert!(!dbc(&[(1, 0, 3), (0, 1, -2)]).is_unsatisfiable(HOPS));
        assert!(dbc(&[(1, 0, 3), (0, 1, -4)]).is_unsatisfiable(HOPS));
    }
}
