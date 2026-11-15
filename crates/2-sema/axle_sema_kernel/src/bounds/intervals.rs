//! The per-term interval store the obligation reads.
//!
//! [`Intervals`] is the interval half of [`crate::bounds::Stores`]: a key's
//! proven `[lo, hi]`, keyed in the same `u32` space as the difference store.
//!
//! Its field is private and its one insertion door, [`Intervals::insert`],
//! stores a crossed range — `lo > hi`, no value — as [`Interval::Empty`]. So
//! `lo ≤ hi` on every stored range is a property of the type rather than a
//! convention each caller keeps: a reader taking a range's `hi` as a bound
//! cannot be handed a top below its own floor, which is the tightening
//! [`crate::bounds::upper_of`] would otherwise take for a proof.

use std::collections::BTreeMap;

use crate::interval::Interval;

/// The per-term interval store: a key's proven `[lo, hi]`. An absent key is ⊤
/// (nothing proven). Keyed in the same `u32` space as the difference store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Intervals {
    by_term: BTreeMap<u32, Interval>,
}

impl Intervals {
    /// No entry — every term ⊤.
    pub fn new() -> Self {
        Intervals::default()
    }

    /// Record `interval` for `key`, normalised: a crossed range denotes no value
    /// and is stored as [`Interval::Empty`]. This is the only door into the
    /// store, so the invariant needs no re-check at the readers.
    pub fn insert(&mut self, key: u32, interval: Interval) {
        self.by_term.insert(key, normalised(interval));
    }

    /// The entry for `key`, or `None` when the term is ⊤ (nothing proven).
    pub fn get(&self, key: u32) -> Option<&Interval> {
        self.by_term.get(&key)
    }

    /// Every stored `(key, interval)`, in key order.
    pub fn iter(&self) -> impl Iterator<Item = (&u32, &Interval)> {
        self.by_term.iter()
    }

    /// `true` when no term has an entry.
    pub fn is_empty(&self) -> bool {
        self.by_term.is_empty()
    }
}

/// A caller-built interval normalised at the door: a crossed range denotes no
/// value and is ⊥.
fn normalised(interval: Interval) -> Interval {
    match interval {
        Interval::Empty => Interval::Empty,
        Interval::Range { lo, hi } => Interval::range(lo, hi),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interval::{Interval, POS_INF};

    #[test]
    fn test_intervals_an_absent_key_is_top_and_an_empty_store_says_so() {
        let store = Intervals::new();
        assert_eq!(store.get(7), None);
        assert!(store.is_empty());
    }

    #[test]
    fn test_intervals_insert_stores_a_crossed_range_as_empty() {
        let mut store = Intervals::new();
        store.insert(3, Interval::Range { lo: 5, hi: 2 });
        assert_eq!(store.get(3), Some(&Interval::Empty));
    }

    #[test]
    fn test_intervals_insert_keeps_a_well_formed_range_verbatim_to_the_extremes() {
        let mut store = Intervals::new();
        let wide = Interval::Range {
            lo: -3,
            hi: POS_INF,
        };
        store.insert(1, wide);
        assert_eq!(store.get(1), Some(&wide));
    }

    #[test]
    fn test_intervals_an_empty_fact_is_stored_and_is_not_the_absent_top() {
        let mut store = Intervals::new();
        store.insert(4, Interval::Empty);
        assert!(
            !store.is_empty(),
            "bottom is a proven fact, not the absent top"
        );
        assert_eq!(store.get(4), Some(&Interval::Empty));
    }

    #[test]
    fn test_intervals_a_second_insert_replaces_the_first() {
        let mut store = Intervals::new();
        store.insert(0, Interval::range(0, 1));
        store.insert(0, Interval::range(5, 9));
        assert_eq!(store.get(0), Some(&Interval::range(5, 9)));
        assert_eq!(store.iter().count(), 1);
    }

    #[test]
    fn test_intervals_iterate_in_key_order_whatever_the_insertion_order() {
        let mut store = Intervals::new();
        for key in [9u32, 2, 5] {
            store.insert(key, Interval::constant(0));
        }
        let keys: Vec<u32> = store.iter().map(|(k, _)| *k).collect();
        assert_eq!(keys, vec![2, 5, 9]);
    }
}
