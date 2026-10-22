//! The per-term interval store the obligation reads.
//!
//! [`Intervals`] is the interval half of [`crate::bounds::Stores`]: a key's
//! proven `[lo, hi]`, keyed in the same `u32` space as the difference store. Its
//! field is private and its one insertion door, [`Intervals::insert`], stores a
//! crossed range — `lo > hi`, no value — as [`Interval::Empty`]. So `lo ≤ hi` on
//! every stored range is a property of the type rather than a convention each
//! caller keeps: a reader taking a range's `hi` as a bound cannot be handed a top
//! below its own floor, which is the tightening [`crate::bounds::upper_of`] would
//! otherwise take for a proof.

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
