//! Type windows — the constant range each term's machine type confines it to,
//! a fact that holds at every node whatever the program does.
//!
//! The difference domain relates terms to each other and cannot derive a
//! constant bound from those relations alone. Two transfers need one:
//!
//! - **The self-step shift** ([`super::shifted_wrapping_edges`]). `x := x + c`
//!   keeps the floor of `x` only when the sum cannot wrap, which it reads off a
//!   ceiling of `x` against κ0. `x < y` gives one only once `y` is bounded.
//! - **A product over an index**, which escapes overflow only through a constant
//!   ceiling of its operand.
//!
//! Entry: the windows the caller notes, one per term, each a true fact about
//! every value the term takes. Exit: the window edges `t − κ0 ≤ hi` and
//! `κ0 − t ≤ −lo` over the interned keys, for the caller to re-assert at every
//! node, and [`TypeWindows::implies`] for a relation the windows already prove.
//!
//! Two notes for one term **meet**: each holds, so their intersection does. A
//! term with no note has no window, which only withholds a bound.
//!
//! Language-agnostic (L0, R-09): `T` is the caller's term, and *which* term has
//! which window is the caller's policy. The kernel holds the arithmetic.

use std::collections::HashMap;
use std::hash::Hash;

use crate::interval::{Interval, NEG_INF, POS_INF};
use crate::relational::{DiffKey, KeyIntern, MaxBound, SENTINEL_KEY};

/// The type windows of one function's terms.
#[derive(Debug)]
pub struct TypeWindows<T> {
    /// The term the caller interns at [`SENTINEL_KEY`]: the constant zero.
    sentinel: T,
    noted: HashMap<T, Interval>,
}

impl<T: Copy + Eq + Hash> TypeWindows<T> {
    /// An empty table; `sentinel` is the constant zero, whose window is `[0, 0]`.
    pub fn new(sentinel: T) -> Self {
        TypeWindows {
            sentinel,
            noted: HashMap::new(),
        }
    }

    /// Records that every value of `term` lies in `window`.
    pub fn note(&mut self, term: T, window: Interval) {
        let known = self.noted.entry(term).or_insert(window);
        *known = known.meet(window);
    }

    /// The window of `term`, or `None` when nothing bounds it.
    fn window_of(&self, term: T) -> Option<(i128, i128)> {
        if term == self.sentinel {
            return Some((0, 0));
        }
        match self.noted.get(&term)? {
            Interval::Range { lo, hi } => Some((*lo, *hi)),
            // Two true notes cannot be disjoint; a contradiction is refused, not used.
            Interval::Empty => None,
        }
    }

    /// Whether the windows alone prove `hi − lo ≤ c`: the largest `hi` minus the
    /// smallest `lo` already fits. Such a relation holds at every node whatever
    /// the body does. Refused when either side is unbounded in the direction
    /// that matters.
    #[must_use]
    pub fn implies(&self, hi: T, lo: T, c: i128) -> bool {
        let (Some((_, ceiling)), Some((floor, _))) = (self.window_of(hi), self.window_of(lo))
        else {
            return false;
        };
        if ceiling == POS_INF || floor == NEG_INF {
            return false;
        }
        // A span beyond `i128` exceeds every `c`, so an overflow is "not implied".
        ceiling.checked_sub(floor).is_some_and(|span| span <= c)
    }

    /// The window edges of every term `keys` interned: `key − κ0 ≤ hi` for a
    /// finite ceiling, `κ0 − key ≤ −lo` for a finite floor.
    pub fn edges(&self, keys: &KeyIntern<T>) -> Vec<(DiffKey, MaxBound)> {
        let mut edges = Vec::new();
        for key in keys.keys().filter(|&key| key != SENTINEL_KEY) {
            let Some(term) = keys.term(key) else {
                continue;
            };
            let Some((floor, ceiling)) = self.window_of(*term) else {
                continue;
            };
            if ceiling != POS_INF {
                edges.push((
                    DiffKey {
                        hi: key,
                        lo: SENTINEL_KEY,
                    },
                    MaxBound { limit: ceiling },
                ));
            }
            if floor != NEG_INF {
                edges.push((
                    DiffKey {
                        hi: SENTINEL_KEY,
                        lo: key,
                    },
                    MaxBound { limit: -floor },
                ));
            }
        }
        edges
    }
}

#[cfg(test)]
mod tests {
    use axle_common::IntKind;

    use super::*;

    const ZERO: u32 = 0;
    const COUNTER: u32 = 1;
    const BOUND: u32 = 2;
    const KEY_CAP: usize = 8;
    const BOUNDED_SIZE: i128 = 100;

    fn keys_of(terms: &[u32]) -> KeyIntern<u32> {
        let mut keys = KeyIntern::new(ZERO, KEY_CAP);
        for &term in terms {
            let _ = keys.intern(term);
        }
        keys
    }

    #[test]
    fn test_windows_imply_answers_false_when_the_span_leaves_i128() {
        // Reddens (panics in debug) on an unchecked `ceiling - floor`.
        const HUGE: u32 = 3;
        const LOW: u32 = 4;
        let mut windows = TypeWindows::new(ZERO);
        windows.note(HUGE, Interval::range(-2, i128::MAX - 1));
        windows.note(LOW, Interval::range(i128::MIN + 2, 0));
        assert!(!windows.implies(HUGE, LOW, i128::MAX));
        assert!(windows.implies(HUGE, ZERO, i128::MAX));
    }

    fn edge(edges: &[(DiffKey, MaxBound)], hi: u32, lo: u32) -> Option<i128> {
        edges
            .iter()
            .find(|(k, _)| k.hi == hi && k.lo == lo)
            .map(|(_, b)| b.limit)
    }

    #[test]
    fn test_windows_edges_bound_a_noted_term_on_both_sides() {
        let keys = keys_of(&[COUNTER]);
        let key = keys.get(&COUNTER).expect("interned");
        let mut windows = TypeWindows::new(ZERO);
        windows.note(COUNTER, Interval::of_kind(IntKind::U8));
        let edges = windows.edges(&keys);
        assert_eq!(edge(&edges, key, SENTINEL_KEY), Some(IntKind::U8.max()));
        assert_eq!(edge(&edges, SENTINEL_KEY, key), Some(0));
    }

    #[test]
    fn test_windows_edges_give_an_unnoted_term_none() {
        let keys = keys_of(&[COUNTER]);
        assert!(TypeWindows::new(ZERO).edges(&keys).is_empty());
    }

    #[test]
    fn test_windows_edges_skip_a_term_never_interned() {
        let mut windows = TypeWindows::new(ZERO);
        windows.note(BOUND, Interval::of_kind(IntKind::I32));
        assert!(windows.edges(&keys_of(&[])).is_empty());
    }

    #[test]
    fn test_windows_note_meets_two_windows_of_one_term() {
        let keys = keys_of(&[BOUND]);
        let key = keys.get(&BOUND).expect("interned");
        let mut windows = TypeWindows::new(ZERO);
        windows.note(BOUND, Interval::of_kind(IntKind::I64));
        windows.note(BOUND, Interval::range(NEG_INF, BOUNDED_SIZE));
        let edges = windows.edges(&keys);
        assert_eq!(edge(&edges, key, SENTINEL_KEY), Some(BOUNDED_SIZE));
        assert_eq!(edge(&edges, SENTINEL_KEY, key), Some(-IntKind::I64.min()));
    }

    #[test]
    fn test_windows_imply_only_what_the_types_alone_bound() {
        let mut windows = TypeWindows::new(ZERO);
        windows.note(COUNTER, Interval::of_kind(IntKind::I64));
        windows.note(BOUND, Interval::of_kind(IntKind::I64));
        let type_max = IntKind::I64.max();
        assert!(windows.implies(COUNTER, ZERO, type_max));
        assert!(!windows.implies(COUNTER, ZERO, type_max - 1));
        assert!(!windows.implies(COUNTER, BOUND, 0));
    }

    #[test]
    fn test_windows_imply_nothing_over_an_unbounded_or_contradicted_term() {
        const UNNOTED: u32 = 3;
        let mut windows = TypeWindows::new(ZERO);
        windows.note(COUNTER, Interval::range(0, BOUNDED_SIZE));
        windows.note(COUNTER, Interval::range(BOUNDED_SIZE + 1, POS_INF));
        windows.note(BOUND, Interval::range(0, POS_INF));
        assert!(!windows.implies(COUNTER, ZERO, POS_INF - 1));
        assert!(!windows.implies(BOUND, ZERO, i128::MAX));
        assert!(!windows.implies(UNNOTED, ZERO, i128::MAX));
    }
}
