//! One row of the difference matrix: what a relaxation from `lo` proved.

use crate::interval::{NEG_INF, POS_INF};

/// The tightest bound on `v − lo` for every `v` a relaxation from `lo` reached,
/// in ascending key order. An absent `v` is [`POS_INF`] — nothing proven.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    reached: Vec<(u32, i128)>,
}

impl Row {
    /// The row of a source the store never names: it reaches only itself.
    pub(super) fn of_source_alone(lo: u32) -> Self {
        Row {
            reached: vec![(lo, 0)],
        }
    }

    /// The row a walk left: `distances[node]` for each of `keys`, which are in
    /// ascending order.
    pub(super) fn of_reached(keys: &[u32], distances: &[i128]) -> Self {
        let reached = keys
            .iter()
            .zip(distances)
            .filter(|&(_, &distance)| distance < POS_INF)
            .map(|(&key, &distance)| (key, distance))
            .collect();
        Row { reached }
    }

    /// The bound on `hi − lo`, or `None` when `hi` was not reached.
    pub fn get(&self, hi: u32) -> Option<i128> {
        self.reached
            .binary_search_by_key(&hi, |&(key, _)| key)
            .ok()
            .map(|at| self.reached[at].1)
    }

    /// `true` when some reached distance is ⊥ — a `MaxBound(NEG_INF)` edge was
    /// composed into the walk, so the constraints behind this row are
    /// unsatisfiable.
    pub fn reaches_bottom(&self) -> bool {
        self.reached
            .iter()
            .any(|&(_, distance)| distance == NEG_INF)
    }

    /// The reached `(key, bound)` pairs, in ascending key order.
    pub fn iter(&self) -> impl Iterator<Item = (u32, i128)> + '_ {
        self.reached.iter().copied()
    }
}
