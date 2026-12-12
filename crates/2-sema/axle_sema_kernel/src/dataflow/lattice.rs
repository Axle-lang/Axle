//! Abstract-domain lattice trait + a canonical map lattice — the seam that
//! binds a domain (an [`Interval`], a per-key environment, …) to the fixpoint
//! solvers in [`crate::dataflow`].
//!
//! [`Lattice`] names the algebra a monotone analysis rides: a bottom, a top,
//! a join, an order, and a widening. The solvers stay generic over it —
//! [`crate::dataflow::forward_dataflow_widened`] seeds every node with
//! `V::bottom()` and folds with `V::join` / `V::widen` supplied as closures — so the domain
//! and the convergence loop compose instead of each analysis re-deriving both.
//!
//! [`MapLattice`] lifts a value domain to a per-key environment
//! `K → V` with the canonical-map discipline **baked into the type**: an absent
//! key reads as ⊤ (unconstrained), and a ⊤ value is never stored. That
//! invariant is what makes structural map equality a sound fixpoint test — two
//! maps denote the same lattice element iff they are `==`, so a solver's
//! `next == prev` check cannot loop forever comparing a stored ⊤ against an
//! absent one.
//!
//! Language-agnostic (L0, R-09): `K` and `V` are caller generics bounded only
//! by [`Ord`] and [`Lattice`]; nothing here names an Axle type.

use std::fmt;

use axle_interval::Interval;

/// An abstract domain: a lattice with a least element (⊥), a greatest element
/// (⊤), a join (least upper bound), the induced order, and a **widening** that
/// guarantees an ascending chain stabilises in bounded steps.
///
/// A monotone analysis drives this to a fixpoint with [`crate::dataflow`]: it
/// seeds at [`Lattice::bottom`] and climbs via [`Lattice::join`] until
/// [`Lattice::le`] holds, applying [`Lattice::widen`] at loop heads so an
/// infinite-height domain still terminates.
///
/// The bound is `Clone + PartialEq`, not [`Ord`] or [`Eq`]: the solvers need
/// to snapshot a state and test whole-state equality (`next == prev`), nothing
/// more. It is deliberately not object-safe — the static [`Lattice::bottom`] /
/// [`Lattice::top`] constructors return `Self` — because the solvers are
/// generic, never trait objects.
pub trait Lattice: Clone + PartialEq {
    /// The least element ⊥ — the most precise / most optimistic state, the
    /// seed a least-fixpoint iteration starts from.
    ///
    /// A domain with no representable ⊥ ([`MapLattice`]) answers its ⊤ here,
    /// which claims nothing. An engine therefore never assumes `bottom` is the
    /// identity of [`join`](Self::join) when it has a state to start from:
    /// [`crate::dataflow::meet_all`] folds from its first input.
    fn bottom() -> Self;

    /// The greatest element ⊤ — the least precise state ("nothing proven").
    /// [`MapLattice`] reads an absent key as this and never stores it, keeping
    /// each lattice element in one canonical representation.
    fn top() -> Self;

    /// Least upper bound `self ⊔ other` — the state a control-flow merge
    /// produces: everything provable on *both* incoming paths.
    fn join(&self, other: &Self) -> Self;

    /// The lattice order `self ⊑ other` (`self` is at least as precise).
    fn le(&self, other: &Self) -> bool;

    /// Widening `self ▽ other` — the loop-fixpoint termination operator. It
    /// over-approximates the join (`self ⊔ other ⊑ self ▽ other`) while
    /// forcing the ascending chain to stabilise.
    ///
    /// The default is the plain join, sound and terminating for a
    /// **finite-height** lattice; an infinite-height domain (e.g. [`Interval`])
    /// overrides it with a genuine widening that jumps a moving endpoint
    /// outward in one step.
    fn widen(&self, other: &Self) -> Self {
        self.join(other)
    }
}

impl Lattice for Interval {
    /// ⊥ is the empty interval (an unreachable / contradictory state).
    fn bottom() -> Self {
        Interval::empty()
    }

    /// ⊤ is the whole integer line `[-∞, +∞]`.
    fn top() -> Self {
        Interval::top()
    }

    fn join(&self, other: &Self) -> Self {
        (*self).join(*other)
    }

    fn le(&self, other: &Self) -> bool {
        (*self).le(*other)
    }

    /// Defers to the interval's inherent ∓∞ widening (a moving endpoint jumps
    /// straight to the sentinel), the termination guarantee a range fixpoint
    /// rides. The threshold-ladder refinement stays a caller concern — the
    /// generic seam carries no landmark table.
    fn widen(&self, other: &Self) -> Self {
        (*self).widen(*other)
    }
}

/// A per-key environment `K → V` over a value lattice `V`, with **absent key =
/// ⊤ (unconstrained)**.
///
/// # Invariant
/// The map is **canonical**: a value equal to `V::top()` is never stored — it
/// is the absent default, so storing it would give one lattice element two
/// representations and break the `a == b` fixpoint test (a solver would compare
/// a stored ⊤ against an absent ⊤ as unequal and iterate forever). Every
/// mutating operation ([`MapLattice::set`], [`MapLattice::join`],
/// [`MapLattice::widen`]) re-establishes it by dropping any ⊤ it would produce.
///
/// The order is pointwise under the absent=⊤ reading: `a ⊑ b` iff
/// `a.get(k) ⊑ b.get(k)` for every key. The empty map is therefore the lattice
/// **⊤** (every key unconstrained), which is why [`MapLattice::join`] moves
/// *toward* the empty map — only a key constrained on both sides can carry a
/// non-⊤ bound through a merge.
///
/// The entries are a `Vec` kept sorted by key, not a hash map, so iteration
/// order is deterministic — a compiler analysis must be reproducible build to
/// build. Not a `BTreeMap` either: these environments are small and are cloned
/// and merged at every node of every solver round, and a contiguous sorted
/// slice makes a clone one copy and a merge one linear walk of both sides.
#[derive(Clone, PartialEq, Eq)]
pub struct MapLattice<K, V> {
    /// Strictly ascending by key; no value equals `V::top()`.
    entries: Vec<(K, V)>,
}

impl<K, V> Default for MapLattice<K, V> {
    /// The all-⊤ environment (nothing constrained) — the lattice ⊤.
    fn default() -> Self {
        MapLattice {
            entries: Vec::new(),
        }
    }
}

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for MapLattice<K, V> {
    /// Printed as a map, in key order — the shape a dump or a trace reads.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct Entries<'a, K, V>(&'a [(K, V)]);
        impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for Entries<'_, K, V> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_map()
                    .entries(self.0.iter().map(|(k, v)| (k, v)))
                    .finish()
            }
        }
        f.debug_struct("MapLattice")
            .field("map", &Entries(&self.entries))
            .finish()
    }
}

impl<K: Ord + Clone, V: Lattice> MapLattice<K, V> {
    /// The all-⊤ environment: every key reads as ⊤ until constrained.
    pub fn new() -> Self {
        Self::default()
    }

    /// Where `k` sits in the sorted entries: `Ok` at its slot, `Err` where it
    /// would be inserted.
    fn slot(&self, k: &K) -> Result<usize, usize> {
        self.entries.binary_search_by(|(e, _)| e.cmp(k))
    }

    /// The stored value for `k`, if constrained.
    fn stored(&self, k: &K) -> Option<&V> {
        self.slot(k).ok().map(|i| &self.entries[i].1)
    }

    /// The constraint proven for `k`, or `V::top()` when the key is absent
    /// (unconstrained) — the absent=⊤ policy in one place.
    pub fn get(&self, k: &K) -> V {
        self.stored(k).cloned().unwrap_or_else(V::top)
    }

    /// Constrain `k` to `v`, preserving the canonical invariant: a ⊤ value is
    /// the absent default, so it drops the key rather than storing it.
    pub fn set(&mut self, k: K, v: V) {
        match (self.slot(&k), v == V::top()) {
            (Ok(i), true) => {
                self.entries.remove(i);
            }
            (Ok(i), false) => self.entries[i].1 = v,
            (Err(_), true) => {}
            (Err(i), false) => self.entries.insert(i, (k, v)),
        }
    }

    /// Unconstrain every key `keep` refuses, in one pass over the entries.
    /// Dropping an entry reads its key as ⊤ again, so the map stays canonical.
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) {
        self.entries.retain(|(k, v)| keep(k, v));
    }

    /// The lattice order `self ⊑ other`, reading an absent key as ⊤. Only the
    /// keys constrained on either side can disagree — outside their union both
    /// sides are ⊤ and `⊤ ⊑ ⊤` holds vacuously — so the union is enough to
    /// check.
    pub fn le(&self, other: &Self) -> bool {
        self.entries
            .iter()
            .map(|(k, _)| k)
            .chain(other.entries.iter().map(|(k, _)| k))
            .all(|k| self.get(k).le(&other.get(k)))
    }

    /// Pointwise join `self ⊔ other` (a control-flow merge). A key present on
    /// only one side is ⊤ on the other, so its join is ⊤ and is dropped —
    /// only the intersection can carry a non-⊤ bound, and any pair that still
    /// joins to ⊤ is dropped too. The result is canonical by construction.
    pub fn join(&self, other: &Self) -> Self {
        let mut entries = Vec::with_capacity(self.entries.len().min(other.entries.len()));
        let mut theirs = other.entries.iter().peekable();
        for (k, va) in &self.entries {
            while theirs.next_if(|(kb, _)| kb < k).is_some() {}
            if let Some((_, vb)) = theirs.next_if(|(kb, _)| kb == k) {
                let j = va.join(vb);
                if j != V::top() {
                    entries.push((k.clone(), j));
                }
            }
        }
        MapLattice { entries }
    }

    /// Pointwise widening `self ▽ other` at a loop head, where `self` carries
    /// the head state and `other` the post-join body state (`self ⊑ other`).
    /// Each key of `self` widens against `other`'s value (⊤ when absent); a key
    /// that widens to ⊤ is dropped, and a key present only in `other` is
    /// body-local — not loop-carried — so it is not widened in.
    ///
    /// The result is canonical, and because every value climbs its own finite
    /// widening chain the map stabilises.
    pub fn widen(&self, other: &Self) -> Self {
        let mut entries = Vec::with_capacity(self.entries.len());
        let mut theirs = other.entries.iter().peekable();
        for (k, ov) in &self.entries {
            while theirs.next_if(|(kb, _)| kb < k).is_some() {}
            let nv = match theirs.next_if(|(kb, _)| kb == k) {
                Some((_, vb)) => vb.clone(),
                None => V::top(),
            };
            let w = ov.widen(&nv);
            if w != V::top() {
                entries.push((k.clone(), w));
            }
        }
        MapLattice { entries }
    }

    /// The constrained `(key, value)` pairs, in ascending key order. Absent
    /// keys (⊤) are not yielded — they are not stored.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries.iter().map(|(k, v)| (k, v))
    }

    /// The number of constrained keys.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// `true` when nothing is constrained — the all-⊤ environment (lattice ⊤).
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl<K: Ord + Clone, V: Lattice> Lattice for MapLattice<K, V> {
    /// The empty (all-⊤) map.
    ///
    /// This domain has **no representable ⊥**: a true bottom would carry `V`'s
    /// bottom at every key, and the canonical sparse form stores only non-⊤
    /// values over the finitely many keys mentioned so far.
    ///
    /// Returning ⊤ here is the safe reading — it claims nothing — and it is
    /// **not** an identity of [`MapLattice::join`] (joining with ⊤ yields ⊤), so
    /// it is never what a reachability-sensitive solver wants as its seed.
    ///
    /// Such a solver wraps this in [`Lifted`], which supplies a genuine ⊥
    /// *outside* the map and never calls this method.
    fn bottom() -> Self {
        Self::new()
    }

    /// The all-⊤ environment — the empty map (every key unconstrained).
    fn top() -> Self {
        Self::new()
    }

    fn join(&self, other: &Self) -> Self {
        MapLattice::join(self, other)
    }

    fn le(&self, other: &Self) -> bool {
        MapLattice::le(self, other)
    }

    fn widen(&self, other: &Self) -> Self {
        MapLattice::widen(self, other)
    }
}

/// A lattice `L` **lifted** with a fresh bottom — the reachability state every
/// flow-sensitive analysis needs and would otherwise hand-roll.
///
/// [`Lifted::Unreached`] is a ⊥ *strictly below* `L`'s own bottom: it means "no
/// path reaches this node yet", not "the facts here are contradictory". That
/// distinction is what makes it the **identity of the merge** — joining an
/// unreached predecessor with a reached one must yield the reached one, whereas
/// joining `L::bottom()` with a state would (correctly, for `L`) yield that
/// state's own join. Modelling reachability as `L::bottom()` instead conflates a
/// node no path reaches with a node every path reaches carrying ⊥ facts.
///
/// A forward solver seeds every node with `Unreached` and lets the entry state
/// be the only [`Lifted::Facts`] in round zero; a node stays `Unreached` until a
/// path actually reaches it. `join` / `widen` are the lifted pointwise
/// operations, so a caller supplies **no** merge closure of its own.
///
/// Language-agnostic (L0, R-09): `L` is a caller generic bounded only by
/// [`Lattice`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lifted<L> {
    /// ⊥ — no path reaches this node. The identity of [`Lattice::join`].
    Unreached,
    /// The `L` element proven at this node.
    Facts(L),
}

impl<L> Lifted<L> {
    /// The carried facts, or `None` when unreached — the read every consumer
    /// makes before querying the domain.
    pub fn facts(&self) -> Option<&L> {
        match self {
            Lifted::Unreached => None,
            Lifted::Facts(l) => Some(l),
        }
    }

    /// `true` when some path reaches this node.
    pub fn is_reached(&self) -> bool {
        matches!(self, Lifted::Facts(_))
    }
}

impl<L: Lattice> Lattice for Lifted<L> {
    /// ⊥ — unreached, the seed a forward solve starts every node at.
    fn bottom() -> Self {
        Lifted::Unreached
    }

    /// ⊤ — reached, carrying `L`'s ⊤ (nothing proven).
    fn top() -> Self {
        Lifted::Facts(L::top())
    }

    /// The lifted join: `Unreached` is the identity, two reached states join
    /// their facts. This is exactly the merge a structured CFG needs at a branch
    /// whose arms are not all reachable.
    fn join(&self, other: &Self) -> Self {
        match (self, other) {
            (Lifted::Unreached, s) | (s, Lifted::Unreached) => s.clone(),
            (Lifted::Facts(a), Lifted::Facts(b)) => Lifted::Facts(a.join(b)),
        }
    }

    /// `⊥ ⊑ everything`; two reached states compare by their facts. A reached
    /// state is never below `Unreached` — becoming reachable is a climb.
    fn le(&self, other: &Self) -> bool {
        match (self, other) {
            (Lifted::Unreached, _) => true,
            (Lifted::Facts(_), Lifted::Unreached) => false,
            (Lifted::Facts(a), Lifted::Facts(b)) => a.le(b),
        }
    }

    /// The lifted widening. First reach takes the new value outright — there is
    /// no prior state to widen *against*, and widening `Unreached` against the
    /// first facts would otherwise have to invent one.
    ///
    /// Past that, `L`'s own widening bounds the chain, so the lifted chain has
    /// height `1 + height(L)` and still stabilises.
    fn widen(&self, other: &Self) -> Self {
        match (self, other) {
            (Lifted::Unreached, s) | (s, Lifted::Unreached) => s.clone(),
            (Lifted::Facts(a), Lifted::Facts(b)) => Lifted::Facts(a.widen(b)),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_interval::{Interval, NEG_INF, POS_INF};

    use super::*;

    // ─────────────────────────────────────────────────────────────────
    // `Lattice for Interval`: the trait ops must agree with Interval's
    // inherent ops on the whole small-endpoint grid, so the impl adds no
    // behaviour of its own — it only re-exposes the algebra to the solvers.
    // ─────────────────────────────────────────────────────────────────

    /// Endpoint ladder mirroring the one in `axle_interval`: small finite values plus the
    /// two ∓∞ sentinels.
    const LADDER: [i128; 7] = [NEG_INF, -2, -1, 0, 1, 2, POS_INF];

    /// Every representable interval over [`LADDER`] — `Empty` plus each
    /// `lo <= hi` pair.
    fn all_intervals() -> Vec<Interval> {
        let mut v = vec![Interval::Empty];
        for &lo in &LADDER {
            for &hi in &LADDER {
                if lo <= hi {
                    v.push(Interval::Range { lo, hi });
                }
            }
        }
        v
    }

    #[test]
    fn test_lattice_interval_bottom_and_top_are_empty_and_full() {
        assert_eq!(<Interval as Lattice>::bottom(), Interval::empty());
        assert_eq!(<Interval as Lattice>::top(), Interval::top());
    }

    #[test]
    fn test_lattice_interval_trait_ops_match_inherent_ops_on_grid() {
        for a in all_intervals() {
            for b in all_intervals() {
                assert_eq!(Lattice::join(&a, &b), a.join(b), "join {a:?}⊔{b:?}");
                assert_eq!(Lattice::le(&a, &b), a.le(b), "le {a:?}⊑{b:?}");
                assert_eq!(Lattice::widen(&a, &b), a.widen(b), "widen {a:?}▽{b:?}");
            }
        }
    }

    #[test]
    fn test_lattice_interval_widen_is_upper_bound_of_join() {
        // The widening contract the solvers rely on: it over-approximates the
        // join, so a fixpoint reached through widening is still sound.
        for a in all_intervals() {
            for b in all_intervals() {
                let w = Lattice::widen(&a, &b);
                assert!(
                    Lattice::join(&a, &b).le(w),
                    "widen {a:?}▽{b:?}={w:?} must be ≥ join"
                );
            }
        }
    }

    // ─────────────────────────────────────────────────────────────────
    // `MapLattice` deterministic grid property tests. Every environment
    // over a two-key universe and a small value grid (including two ranges
    // that JOIN to ⊤, exercising the canonical drop) is enumerated, so a
    // bug in join / widen / the invariant surfaces as a failing map pair,
    // not a hand-picked example. Pointwise ops are per-key independent, so
    // two keys exercise the whole interaction surface.
    // ─────────────────────────────────────────────────────────────────

    const KEYS: [u8; 2] = [0, 1];

    /// Value grid: ⊤ (the absent default), ⊥, a finite range, and the two
    /// half-lines whose join is ⊤ — so `join` is forced to drop a key.
    fn grid_values() -> Vec<Interval> {
        vec![
            Interval::top(),
            Interval::Empty,
            Interval::range(0, 1),
            Interval::Range { lo: NEG_INF, hi: 0 },
            Interval::Range { lo: 0, hi: POS_INF },
        ]
    }

    /// Every canonical environment over [`KEYS`] × [`grid_values`], built
    /// through `set` so the ⊤ default is dropped exactly as production does.
    fn all_maps() -> Vec<MapLattice<u8, Interval>> {
        let vals = grid_values();
        let n = vals.len();
        let total = n.pow(KEYS.len() as u32);
        (0..total)
            .map(|code| {
                let mut c = code;
                let mut m = MapLattice::new();
                for &k in &KEYS {
                    let v = vals[c % n];
                    c /= n;
                    m.set(k, v);
                }
                m
            })
            .collect()
    }

    /// The canonical-map invariant: no stored value equals ⊤. A violation is
    /// exactly the state that spins a fixpoint forever, so it must be
    /// unrepresentable after any operation.
    fn assert_canonical(m: &MapLattice<u8, Interval>) {
        for (k, v) in m.iter() {
            assert!(
                *v != Interval::top(),
                "key {k} stored the ⊤ default — map is non-canonical"
            );
        }
    }

    #[test]
    fn test_map_set_drops_the_top_default() {
        let mut m = MapLattice::new();
        m.set(0u8, Interval::range(0, 5));
        assert_eq!(m.get(&0), Interval::range(0, 5));
        m.set(0u8, Interval::top());
        assert!(m.is_empty(), "storing ⊤ must drop the key");
        assert_canonical(&m);
    }

    #[test]
    fn test_map_get_absent_key_is_top() {
        let m: MapLattice<u8, Interval> = MapLattice::new();
        assert_eq!(m.get(&7), Interval::top());
    }

    #[test]
    fn test_map_join_keeps_only_the_intersection() {
        // Key 0 constrained on both sides → joined; key 1 only on one side is
        // ⊤ on the other → dropped.
        let mut a = MapLattice::new();
        let mut b = MapLattice::new();
        a.set(0u8, Interval::range(0, 5));
        a.set(1u8, Interval::range(0, 3));
        b.set(0u8, Interval::range(2, 9));
        let j = a.join(&b);
        assert_eq!(j.get(&0), Interval::range(0, 9));
        assert_eq!(j.get(&1), Interval::top());
        assert_eq!(j.len(), 1);
        assert_canonical(&j);
    }

    #[test]
    fn test_map_join_pair_joining_to_top_is_dropped() {
        // [-∞,0] ⊔ [0,+∞] = ⊤: the key is present on both sides yet must not
        // be stored, or the fixpoint compares a stored ⊤ against an absent one.
        let mut a = MapLattice::new();
        let mut b = MapLattice::new();
        a.set(0u8, Interval::Range { lo: NEG_INF, hi: 0 });
        b.set(0u8, Interval::Range { lo: 0, hi: POS_INF });
        let j = a.join(&b);
        assert!(j.is_empty());
        assert_canonical(&j);
    }

    #[test]
    fn test_map_widen_key_widening_to_top_is_dropped() {
        // A head bound that moves outward on both ends with no bound to hold it
        // widens to ⊤ and is dropped — the reason a bound-losing loop converges
        // instead of oscillating.
        let mut old = MapLattice::new();
        let mut new = MapLattice::new();
        old.set(0u8, Interval::range(0, 10));
        new.set(0u8, Interval::range(-5, 5000));
        let w = old.widen(&new);
        assert!(w.is_empty());
        assert_canonical(&w);
    }

    #[test]
    fn test_map_widen_key_absent_from_old_is_not_carried() {
        // A key seen only in the body state is loop-body-local, never widened
        // into the head.
        let mut new = MapLattice::new();
        new.set(1u8, Interval::range(0, 3));
        let w = MapLattice::new().widen(&new);
        assert!(w.is_empty());
    }

    #[test]
    fn prop_map_join_is_upper_bound_and_canonical() {
        for a in all_maps() {
            for b in all_maps() {
                let j = a.join(&b);
                assert!(a.le(&j), "join must be ≥ left: {a:?} ⋢ {j:?}");
                assert!(b.le(&j), "join must be ≥ right: {b:?} ⋢ {j:?}");
                assert_canonical(&j);
            }
        }
    }

    #[test]
    fn prop_map_join_is_monotone() {
        // a ⊑ a' ⇒ join(a,b) ⊑ join(a',b), in both arguments.
        let maps = all_maps();
        for a in &maps {
            for a2 in &maps {
                if !a.le(a2) {
                    continue;
                }
                for b in &maps {
                    assert!(
                        a.join(b).le(&a2.join(b)),
                        "join not monotone in arg1: {a:?}⊑{a2:?}"
                    );
                    assert!(
                        b.join(a).le(&b.join(a2)),
                        "join not monotone in arg2: {a:?}⊑{a2:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn prop_map_widen_is_upper_bound_and_canonical() {
        // widen ⊒ join, and the result stays canonical — the two facts a
        // sound, terminating loop fixpoint rides.
        for a in all_maps() {
            for b in all_maps() {
                let w = a.widen(&b);
                assert!(a.join(&b).le(&w), "widen {a:?}▽{b:?}={w:?} must be ≥ join");
                assert_canonical(&w);
            }
        }
    }

    #[test]
    fn prop_map_widen_ascending_chain_terminates() {
        // From any start, feeding an ever-growing environment must stabilise
        // in a bounded number of widening steps — the termination guarantee a
        // loop fixpoint depends on. A regression that stored a ⊤ (non-canonical
        // map) would make `next == acc` never hold and blow the step bound.
        for start in all_maps() {
            let mut acc = start;
            let mut steps: i128 = 0;
            loop {
                let mut grown = MapLattice::new();
                for &k in &KEYS {
                    grown.set(k, acc.get(&k).join(Interval::range(-steps, steps)));
                }
                let next = acc.widen(&grown);
                if next == acc {
                    break;
                }
                acc = next;
                steps += 1;
                assert!(steps <= 6, "widen chain did not stabilise in ≤6 steps");
            }
        }
    }

    #[test]
    fn test_map_default_is_the_all_top_environment() {
        let m: MapLattice<u8, Interval> = MapLattice::default();
        assert!(m.is_empty());
        assert_eq!(m.get(&0), Interval::top());
        // ⊤ is the greatest element: every map is ⊑ the empty (all-⊤) map.
        for other in all_maps() {
            assert!(other.le(&m), "{other:?} must be ⊑ the all-⊤ map");
        }
    }

    // ─────────────────────────────────────────────────────────────────
    // `Lifted<L>`: the reachability lift. The property that earns it a
    // place in the kernel is that `Unreached` is the *identity* of the
    // merge — the one thing a hand-rolled `enum St` gets wrong by
    // reaching for `L::bottom()` instead.
    // ─────────────────────────────────────────────────────────────────

    /// A representative ladder of lifted states over the interval domain.
    fn all_lifted() -> Vec<Lifted<Interval>> {
        let mut v = vec![Lifted::Unreached];
        for iv in [
            Interval::empty(),
            Interval::range(0, 0),
            Interval::range(-2, 3),
            Interval::range(1, POS_INF),
            Interval::top(),
        ] {
            v.push(Lifted::Facts(iv));
        }
        v
    }

    #[test]
    fn test_lifted_unreached_is_the_join_identity() {
        for s in all_lifted() {
            assert_eq!(Lifted::Unreached.join(&s), s, "⊥ ⊔ s must be s");
            assert_eq!(s.join(&Lifted::Unreached), s, "s ⊔ ⊥ must be s");
        }
    }

    #[test]
    fn test_lifted_join_is_commutative_associative_and_above_both() {
        for a in all_lifted() {
            for b in all_lifted() {
                let ab = a.join(&b);
                assert_eq!(ab, b.join(&a), "join must commute: {a:?} {b:?}");
                assert!(a.le(&ab) && b.le(&ab), "join must dominate both operands");
                for c in all_lifted() {
                    assert_eq!(
                        a.join(&b).join(&c),
                        a.join(&b.join(&c)),
                        "join must associate: {a:?} {b:?} {c:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_lifted_unreached_is_strictly_below_a_contradictory_reached_state() {
        // The distinction the lift exists for: an unreached node is NOT the same
        // as a node reached with `L`'s own ⊥. Modelling reachability as
        // `L::bottom()` would make these two equal and break the merge.
        let bottom_facts = Lifted::Facts(Interval::empty());
        assert_ne!(Lifted::<Interval>::Unreached, bottom_facts);
        assert!(Lifted::<Interval>::Unreached.le(&bottom_facts));
        assert!(!bottom_facts.le(&Lifted::Unreached));
        assert_eq!(
            Lifted::<Interval>::Unreached.join(&bottom_facts),
            bottom_facts,
            "⊥-lift joined with a contradictory reached state stays reached"
        );
    }

    #[test]
    fn test_lifted_widen_over_approximates_the_join_and_first_reach_takes_the_value() {
        for a in all_lifted() {
            for b in all_lifted() {
                let w = a.widen(&b);
                assert!(
                    a.join(&b).le(&w),
                    "widen must over-approximate join: {a:?} ▽ {b:?}"
                );
            }
        }
        // First reach adopts the candidate outright — there is no prior state to
        // widen against.
        let first = Lifted::Facts(Interval::range(0, 4));
        assert_eq!(Lifted::Unreached.widen(&first), first);
    }

    #[test]
    fn test_lifted_bottom_top_and_accessors() {
        assert_eq!(Lifted::<Interval>::bottom(), Lifted::Unreached);
        assert_eq!(Lifted::<Interval>::top(), Lifted::Facts(Interval::top()));
        assert!(!Lifted::<Interval>::Unreached.is_reached());
        assert_eq!(Lifted::<Interval>::Unreached.facts(), None);
        let f = Lifted::Facts(Interval::range(1, 2));
        assert!(f.is_reached());
        assert_eq!(f.facts(), Some(&Interval::range(1, 2)));
    }

    #[test]
    fn test_map_set_on_a_constrained_key_replaces_the_value_in_place() {
        let mut m = MapLattice::new();
        m.set(0u8, Interval::range(0, 5));
        m.set(0u8, Interval::range(1, 2));
        assert_eq!(m.len(), 1, "one key, one entry");
        assert_eq!(m.get(&0), Interval::range(1, 2));
    }

    #[test]
    fn test_map_set_top_on_an_absent_key_stores_nothing() {
        let mut m: MapLattice<u8, Interval> = MapLattice::new();
        m.set(5u8, Interval::top());
        assert!(m.is_empty());
        assert_canonical(&m);
    }

    #[test]
    fn test_map_le_the_all_top_environment_is_never_below_a_constrained_one() {
        let mut constrained = MapLattice::new();
        constrained.set(0u8, Interval::range(0, 1));
        let top: MapLattice<u8, Interval> = MapLattice::new();
        assert!(constrained.le(&top));
        assert!(
            !top.le(&constrained),
            "top is not below a constrained environment"
        );
    }

    #[test]
    fn test_map_join_with_the_all_top_environment_is_the_all_top_environment() {
        let mut constrained = MapLattice::new();
        constrained.set(0u8, Interval::range(0, 1));
        constrained.set(3u8, Interval::range(-4, -2));
        let top: MapLattice<u8, Interval> = MapLattice::new();
        assert_eq!(constrained.join(&top), top);
        assert_eq!(top.join(&constrained), top);
    }

    #[test]
    fn test_map_a_bottom_value_is_stored_because_only_top_is_the_absent_default() {
        let mut m = MapLattice::new();
        m.set(2u8, Interval::empty());
        assert_eq!(m.len(), 1);
        assert_eq!(m.get(&2), Interval::empty());
        assert_canonical(&m);
    }

    #[test]
    fn test_map_join_and_widen_with_itself_leave_every_environment_unchanged() {
        for a in all_maps() {
            assert_eq!(a.join(&a), a, "join must be idempotent: {a:?}");
            assert_eq!(
                a.widen(&a),
                a,
                "widening a state with itself must not move it: {a:?}"
            );
        }
    }

    #[test]
    fn test_map_join_is_commutative_over_the_grid() {
        let maps = all_maps();
        for a in &maps {
            for b in &maps {
                assert_eq!(a.join(b), b.join(a), "join must commute: {a:?} {b:?}");
            }
        }
    }

    #[test]
    fn test_lattice_interval_top_absorbs_every_join_and_widening() {
        for a in all_intervals() {
            assert_eq!(
                Lattice::join(&Interval::top(), &a),
                Interval::top(),
                "top join {a:?}"
            );
            assert_eq!(
                Lattice::widen(&Interval::top(), &a),
                Interval::top(),
                "top widen {a:?}"
            );
        }
    }

    #[test]
    fn test_lattice_interval_bottom_is_the_join_identity_on_the_grid() {
        for a in all_intervals() {
            assert_eq!(
                Lattice::join(&Interval::empty(), &a),
                a,
                "bottom join {a:?}"
            );
            assert_eq!(
                Lattice::join(&a, &Interval::empty()),
                a,
                "{a:?} join bottom"
            );
        }
    }

    #[test]
    fn test_lifted_widen_chain_reaches_top_and_top_stays_put() {
        let candidates = [
            Interval::range(0, 0),
            Interval::range(0, 1),
            Interval::range(-1, 1),
        ];
        let mut state: Lifted<Interval> = Lifted::Unreached;
        for candidate in candidates {
            state = state.widen(&Lifted::Facts(candidate));
        }
        assert_eq!(state, Lifted::Facts(Interval::top()));
        assert_eq!(state.widen(&Lifted::Facts(Interval::range(-9, 9))), state);
    }

    #[test]
    fn test_lifted_le_is_reflexive_and_transitive_on_the_ladder() {
        let ladder = all_lifted();
        for a in &ladder {
            assert!(a.le(a), "reflexive: {a:?}");
            for b in &ladder {
                for c in &ladder {
                    if a.le(b) && b.le(c) {
                        assert!(a.le(c), "transitive: {a:?} {b:?} {c:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn test_map_retain_drops_exactly_the_refused_keys() {
        let mut m = MapLattice::new();
        for key in 0u8..6 {
            m.set(key, Interval::constant(i128::from(key)));
        }
        m.retain(|key, _| key % 2 == 0);
        let kept: Vec<u8> = m.iter().map(|(key, _)| *key).collect();
        assert_eq!(kept, [0, 2, 4]);
        assert_eq!(m.get(&1), Interval::top(), "a dropped key reads as top");
        assert_eq!(m.get(&4), Interval::constant(4));
    }

    #[test]
    fn test_map_retain_decides_on_the_value_too() {
        let mut m = MapLattice::new();
        m.set(0u8, Interval::constant(1));
        m.set(1u8, Interval::constant(9));
        m.retain(|_, value| *value == Interval::constant(9));
        assert_eq!(m.len(), 1);
        assert_eq!(m.get(&1), Interval::constant(9));
    }

    #[test]
    fn test_map_retain_keeping_everything_changes_nothing() {
        for m in all_maps() {
            let mut kept = m.clone();
            kept.retain(|_, _| true);
            assert_eq!(kept, m);
        }
    }

    #[test]
    fn test_map_retain_refusing_everything_is_the_all_top_environment() {
        for mut m in all_maps() {
            m.retain(|_, _| false);
            assert!(m.is_empty());
        }
    }

    #[test]
    fn test_map_retain_matches_setting_each_refused_key_to_top() {
        for m in all_maps() {
            let mut retained = m.clone();
            retained.retain(|key, _| *key != 0);
            let mut reset = m.clone();
            reset.set(0, Interval::top());
            assert_eq!(retained, reset);
            assert_canonical(&retained);
        }
    }
}
