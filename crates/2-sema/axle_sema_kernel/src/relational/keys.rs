//! Opaque key interning — the table that turns a caller's *terms* into the bare
//! `u32` the difference-bound domain speaks.
//!
//! [`super`] never learns what a key means: it holds `DiffKey { hi, lo }` over
//! `u32` and the arithmetic that composes them. Something has to assign those
//! `u32`s, and every analysis riding the domain needs the same three properties
//! from that assignment — which is why it is a kernel primitive rather than a
//! table each analysis rewrites:
//!
//! - **A reserved sentinel at key 0.** The constant zero (κ0) is what lets
//!   non-negativity ride the same graph as everything else: `i ≥ 0` is the edge
//!   `κ0 − i ≤ 0`. Its key must be fixed and known before any term is seen.
//! - **A hard cap, refused conservatively.** A term minted past the cap yields
//!   [`None`], and a caller that cannot key a term simply does not relate it —
//!   its bounds stay unproven, its checks stay in. The cap is what stops a
//!   pathological function from growing an unbounded constraint graph inside a
//!   per-node transfer.
//! - **Deterministic iteration.** Keys are handed out in first-sight order and
//!   iterated in key order, so two runs over the same input produce the same
//!   key space. A compiler analysis whose key numbering varied run to run would
//!   make its own output vary — and this domain's hop budget makes the numbering
//!   observable.
//!
//! Language-agnostic (L0, R-09): `T` is a caller generic. `axle_sema` supplies
//! its `Term` enum and the *policy* of which HIR shape becomes which term; the
//! kernel supplies the table.

use std::collections::HashMap;
use std::hash::Hash;

/// The key reserved for the caller's sentinel term, minted before any other.
///
/// The domain composes non-negativity through it (`κ0 − i ≤ 0` reads `i ≥ 0`),
/// so consumers may name it as a literal endpoint without consulting the table.
pub const SENTINEL_KEY: u32 = 0;

/// The most terms a table can hold, sentinel included: the largest count whose
/// keys (`0..count`) all fit a `u32` and whose `count` itself does too.
pub const MAX_TERMS: usize = u32::MAX as usize;

/// A term → `u32` interning table with a reserved sentinel and a hard capacity.
///
/// Backed by a `Vec` for key → term (the key *is* the index, so iteration is in
/// mint order and therefore deterministic) plus a [`HashMap`] for the reverse
/// lookup.
#[derive(Clone, Debug)]
pub struct KeyIntern<T> {
    /// Key → term. `by_key[k as usize]` is the term interned as `k`; index 0 is
    /// the sentinel.
    by_key: Vec<T>,
    /// Term → key.
    to_key: HashMap<T, u32>,
    /// The maximum number of distinct terms, sentinel included.
    cap: usize,
}

impl<T: Clone + Eq + Hash> KeyIntern<T> {
    /// A table holding at most `cap` terms, with `sentinel` already interned as
    /// [`SENTINEL_KEY`].
    ///
    /// `cap` is clamped to at least 1 — the sentinel always has a key, so a
    /// caller passing 0 gets a table that can hold only κ0 rather than one whose
    /// sentinel key is a lie. It is also clamped to [`MAX_TERMS`], so every key
    /// fits the `u32` it is minted as and none wraps onto another term.
    pub fn new(sentinel: T, cap: usize) -> Self {
        let mut to_key = HashMap::new();
        to_key.insert(sentinel.clone(), SENTINEL_KEY);
        KeyIntern {
            by_key: vec![sentinel],
            to_key,
            cap: cap.clamp(1, MAX_TERMS),
        }
    }

    /// The key for `t`, minting a fresh one on first sight.
    ///
    /// [`None`] once the cap is reached — the **conservative** answer: a caller
    /// that cannot key a term must not relate it, so its accesses keep their
    /// checks.
    ///
    /// Never evicts: a key, once handed out, denotes the same term for
    /// the table's whole life, because edges already stored name it.
    #[must_use]
    pub fn intern(&mut self, t: T) -> Option<u32> {
        if let Some(&k) = self.to_key.get(&t) {
            return Some(k);
        }
        if self.by_key.len() >= self.cap {
            return None;
        }
        let k = self.by_key.len() as u32;
        self.by_key.push(t.clone());
        self.to_key.insert(t, k);
        Some(k)
    }

    /// The key for `t` if it was already interned, without minting. Use when a
    /// missing term should *not* consume capacity — a read-only query.
    pub fn get(&self, t: &T) -> Option<u32> {
        self.to_key.get(t).copied()
    }

    /// The term a key denotes, or [`None`] for a key this table never minted.
    pub fn term(&self, key: u32) -> Option<&T> {
        self.by_key.get(key as usize)
    }

    /// Every interned key, in mint order (so, ascending).
    pub fn keys(&self) -> impl Iterator<Item = u32> + '_ {
        0..self.by_key.len() as u32
    }

    /// The keys whose term satisfies `pred`, in ascending order — the shape
    /// every "which keys are fields / lengths / counters" query takes.
    pub fn keys_where<P: Fn(&T) -> bool>(&self, pred: P) -> Vec<u32> {
        self.by_key
            .iter()
            .enumerate()
            .filter(|(_, t)| pred(t))
            .map(|(k, _)| k as u32)
            .collect()
    }

    /// The number of interned terms, sentinel included.
    pub fn len(&self) -> usize {
        self.by_key.len()
    }

    /// `true` when only the sentinel is interned.
    pub fn is_empty(&self) -> bool {
        self.by_key.len() <= 1
    }

    /// `true` when the cap is reached, so [`intern`](Self::intern) can only
    /// refuse from here on.
    pub fn is_full(&self) -> bool {
        self.by_key.len() >= self.cap
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for a caller's term vocabulary — the kernel never sees a real
    /// one, so the tests use an enum that is deliberately not Axle's.
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
    enum T {
        Zero,
        Var(u32),
        Len(u32),
    }

    #[test]
    fn test_the_sentinel_owns_key_zero_before_anything_is_interned() {
        // Load-bearing: the domain composes `i >= 0` as the edge `κ0 − i ≤ 0`
        // and names κ0 as a literal `0`, so the sentinel's key cannot depend on
        // what the caller happens to intern first.
        let t: KeyIntern<T> = KeyIntern::new(T::Zero, 8);
        assert_eq!(t.get(&T::Zero), Some(SENTINEL_KEY));
        assert_eq!(SENTINEL_KEY, 0);
        assert_eq!(t.term(0), Some(&T::Zero));
        assert!(t.is_empty(), "only the sentinel is interned");
    }

    #[test]
    fn test_interning_is_idempotent_and_mints_in_first_sight_order() {
        let mut t = KeyIntern::new(T::Zero, 8);
        assert_eq!(t.intern(T::Var(7)), Some(1));
        assert_eq!(t.intern(T::Len(3)), Some(2));
        assert_eq!(t.intern(T::Var(7)), Some(1), "a re-intern is stable");
        assert_eq!(t.intern(T::Zero), Some(0), "the sentinel re-interns to 0");
        assert_eq!(t.len(), 3);
        assert_eq!(t.keys().collect::<Vec<_>>(), vec![0, 1, 2]);
    }

    #[test]
    fn test_the_cap_refuses_rather_than_evicting() {
        // Refusal is the conservative answer: an unkeyed term is simply never
        // related, so its accesses keep their checks. Evicting would be a
        // silent OOB — stored edges still name the evicted key.
        let mut t = KeyIntern::new(T::Zero, 3);
        assert_eq!(t.intern(T::Var(0)), Some(1));
        assert_eq!(t.intern(T::Var(1)), Some(2));
        assert!(t.is_full());
        assert_eq!(t.intern(T::Var(2)), None, "past the cap ⇒ refused");
        // The refusal changes nothing already interned.
        assert_eq!(t.get(&T::Var(0)), Some(1));
        assert_eq!(t.get(&T::Var(1)), Some(2));
        assert_eq!(t.len(), 3);
        // …and a re-intern of an existing term still succeeds when full.
        assert_eq!(t.intern(T::Var(1)), Some(2));
    }

    #[test]
    fn test_a_cap_of_zero_still_holds_the_sentinel() {
        let mut t = KeyIntern::new(T::Zero, 0);
        assert_eq!(t.get(&T::Zero), Some(0), "the sentinel key is never a lie");
        assert_eq!(t.intern(T::Var(0)), None);
    }

    #[test]
    fn test_a_cap_past_the_key_width_is_clamped_to_it() {
        let t = KeyIntern::new(T::Zero, usize::MAX);
        assert_eq!(t.cap, MAX_TERMS, "a key is a u32 and must not wrap");
    }

    #[test]
    fn test_get_does_not_mint_and_does_not_consume_capacity() {
        let mut t = KeyIntern::new(T::Zero, 2);
        assert_eq!(t.get(&T::Var(9)), None);
        assert_eq!(t.len(), 1, "a failed lookup interns nothing");
        assert_eq!(t.intern(T::Var(9)), Some(1), "the slot was still free");
    }

    #[test]
    fn test_term_round_trips_and_an_unminted_key_is_none() {
        let mut t = KeyIntern::new(T::Zero, 8);
        let k = t.intern(T::Len(42)).expect("under the cap");
        assert_eq!(t.term(k), Some(&T::Len(42)));
        assert_eq!(t.term(99), None);
    }

    #[test]
    fn test_keys_where_selects_a_category_in_ascending_order() {
        // The "which keys are lengths" query every consumer makes, and it must
        // come back ordered — a set fed to a closure/pin rectangle should not
        // vary run to run.
        let mut t = KeyIntern::new(T::Zero, 16);
        for term in [T::Var(0), T::Len(0), T::Var(1), T::Len(1), T::Var(2)] {
            t.intern(term).expect("under the cap");
        }
        assert_eq!(
            t.keys_where(|x| matches!(x, T::Len(_))),
            vec![2, 4],
            "lengths, ascending"
        );
        assert_eq!(t.keys_where(|x| matches!(x, T::Var(_))), vec![1, 3, 5]);
        assert_eq!(t.keys_where(|x| matches!(x, T::Zero)), vec![0]);
    }

    #[test]
    fn test_iteration_order_is_reproducible_across_tables() {
        // Determinism: the same intern sequence yields the same key space, and
        // the same category selection, every time. A `HashMap`-order iteration
        // would not guarantee this — and the domain's hop budget makes the key
        // numbering observable in what gets elided.
        let build = || {
            let mut t = KeyIntern::new(T::Zero, 64);
            for i in 0..20u32 {
                t.intern(T::Var(i)).expect("under the cap");
                t.intern(T::Len(i)).expect("under the cap");
            }
            (
                t.keys().collect::<Vec<_>>(),
                t.keys_where(|x| matches!(x, T::Len(_))),
            )
        };
        assert_eq!(build(), build());
    }

    #[test]
    fn test_intern_a_cap_of_one_holds_only_the_sentinel() {
        let mut t: KeyIntern<T> = KeyIntern::new(T::Zero, 1);
        assert_eq!(
            t.intern(T::Var(0)),
            None,
            "the sentinel fills the only slot"
        );
        assert!(t.is_full());
        assert_eq!(t.get(&T::Zero), Some(SENTINEL_KEY));
    }

    #[test]
    fn test_is_empty_flips_once_a_real_term_is_interned() {
        let mut t: KeyIntern<T> = KeyIntern::new(T::Zero, 8);
        assert!(t.is_empty());
        assert_eq!(t.intern(T::Len(0)), Some(1));
        assert!(!t.is_empty());
    }

    #[test]
    fn test_keys_of_a_fresh_table_is_the_sentinel_alone() {
        let t: KeyIntern<T> = KeyIntern::new(T::Zero, 8);
        assert_eq!(t.keys().collect::<Vec<_>>(), vec![SENTINEL_KEY]);
        assert_eq!(t.keys_where(|_| true), vec![SENTINEL_KEY]);
    }
}
