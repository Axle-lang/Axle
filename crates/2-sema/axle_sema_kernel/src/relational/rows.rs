//! Many [`query_diff`](super::query_diff) questions asked of one unchanged store.
//!
//! A single query lays the store out and walks it from its `lo`. Asked pair by
//! pair, the same store is laid out once per pair and walked once per pair,
//! although every pair sharing a `lo` reads the same row. [`StoreRows`] lays the
//! store out once and walks each `lo` at most once.

use std::collections::HashMap;

use crate::relational::{row_bound, Dbc, Graph, Row};

/// One store, answering any number of difference queries.
pub struct StoreRows {
    graph: Graph,
    max_hops: u32,
    /// The rows already walked, by their `lo`.
    walked: HashMap<u32, Row>,
}

impl StoreRows {
    /// Lay `dbc` out for queries bounded by `max_hops`.
    pub fn of(dbc: &Dbc, max_hops: u32) -> Self {
        StoreRows {
            graph: Graph::of(dbc),
            max_hops,
            walked: HashMap::new(),
        }
    }

    /// The tightest bound on `hi − lo`: what [`query_diff`](super::query_diff)
    /// answers for the store this was built from.
    pub fn diff(&mut self, hi: u32, lo: u32) -> i128 {
        if hi == lo {
            return 0;
        }
        let graph = &self.graph;
        let max_hops = self.max_hops;
        let row = self
            .walked
            .entry(lo)
            .or_insert_with(|| graph.relax(lo, max_hops).0);
        row_bound(row, hi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relational::{query_diff, DiffKey, MaxBound};

    const MAX_HOPS: u32 = 4;
    const KEY_COUNT: u32 = 6;

    /// A cycle, a chain and a key no edge names (5).
    fn store() -> Dbc {
        let mut d = Dbc::new();
        for (hi, lo, c) in [
            (0u32, 1u32, -1i128),
            (1, 2, -1),
            (2, 0, 3),
            (3, 0, -2),
            (4, 3, 7),
        ] {
            d.set(DiffKey::new(hi, lo), MaxBound { limit: c });
        }
        d
    }

    #[test]
    fn test_store_rows_diff_matches_query_diff_for_every_pair() {
        let d = store();
        let mut rows = StoreRows::of(&d, MAX_HOPS);
        for hi in 0..KEY_COUNT {
            for lo in 0..KEY_COUNT {
                assert_eq!(
                    rows.diff(hi, lo),
                    query_diff(&d, hi, lo, MAX_HOPS),
                    "hi={hi} lo={lo}"
                );
            }
        }
    }

    #[test]
    fn test_store_rows_diff_answers_the_same_on_a_second_ask() {
        let mut rows = StoreRows::of(&store(), MAX_HOPS);
        let first = rows.diff(3, 1);
        assert_eq!(rows.diff(3, 1), first);
        assert_eq!(first, query_diff(&store(), 3, 1, MAX_HOPS));
    }

    #[test]
    fn test_store_rows_diff_of_a_key_with_itself_is_zero() {
        let mut rows = StoreRows::of(&store(), MAX_HOPS);
        assert_eq!(rows.diff(2, 2), 0);
    }
}
