//! Names collapsed onto the storage they reach — the identity half of
//! [`super::ReleaseLedger`].
//!
//! # Role
//!
//! A resource is released once. Deciding that means deciding **what "once"
//! counts over**, and it is not the name: `let b = a`, `a = c`, a field read
//! parked in a local, a handle copied into a second binding — each gives one
//! piece of storage a second name, and a releaser filed against each name is a
//! double free. [`Backings`] is the union–find that makes "one backing,
//! however many names" a representable fact rather than a set of pairwise skip
//! rules maintained by hand at every producer.
//!
//! Entry invariant: a name is unknown until [`Backings::intern`] mints it.
//! Exit invariant: two names that have ever been [`Backings::union`]ed report
//! the same [`BackingId`] forever after, and every id ever returned stays
//! valid — a merge changes which id is *current* for a name, never invalidates
//! one already handed out (`resolve` maps any id to the live root).
//!
//! Language-agnostic (L0, R-09): `K` is a caller generic bounded only by
//! `Eq + Hash + Clone`. Nothing here names an Axle type.

use std::collections::HashMap;
use std::hash::Hash;

/// Dense identity of one **backing** — one piece of storage, however many
/// names reach it.
///
/// Minted in interning order, so an ordered map keyed on it iterates
/// deterministically: a compiler's output must not depend on hash order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct BackingId(pub(super) usize);

impl BackingId {
    /// The dense index, for a caller keeping its own side table.
    pub fn index(self) -> usize {
        self.0
    }
}

/// What a [`Backings::union`] did: the surviving identity, and the one that
/// stopped being a root.
///
/// The second half is reported rather than absorbed. Merging two backings that
/// each carried a filed release is the moment a double free would have been
/// created, and a caller that must move or drop state keyed on the losing id
/// needs to be told which id that was.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Merge {
    /// The identity both names denote from here on.
    pub root: BackingId,
    /// The identity that was absorbed, or `None` when both names already
    /// denoted the same backing (the union was a no-op).
    pub absorbed: Option<BackingId>,
}

/// Union–find over caller names, collapsing every alias onto one backing.
pub struct Backings<K> {
    /// `parent[i]` — the next hop toward `i`'s root; `parent[i] == i` at a root.
    parent: Vec<usize>,
    /// The backing each name was interned into. Never iterated, so a hash map
    /// costs no determinism.
    of_name: HashMap<K, usize>,
}

impl<K> Default for Backings<K> {
    fn default() -> Self {
        Backings {
            parent: Vec::new(),
            of_name: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash + Clone> Backings<K> {
    /// An empty universe: no name, no backing.
    pub fn new() -> Self {
        Self::default()
    }

    /// The backing `name` denotes, minting a fresh one the first time it is
    /// seen. Idempotent: a second call on the same name returns the same
    /// backing, merged or not.
    pub fn intern(&mut self, name: K) -> BackingId {
        match self.of_name.get(&name).copied() {
            Some(i) => BackingId(self.root_compressing(i)),
            None => {
                let i = self.parent.len();
                self.parent.push(i);
                self.of_name.insert(name, i);
                BackingId(i)
            }
        }
    }

    /// The backing `name` denotes, or `None` when it was never interned.
    ///
    /// Read-only, so it walks the chain without compressing it. The chains are
    /// bounded by the alias depth of one function body, and paying a hop here
    /// is worth not making every query need a mutable borrow.
    pub fn find(&self, name: &K) -> Option<BackingId> {
        self.of_name.get(name).map(|&i| BackingId(self.root(i)))
    }

    /// The live identity of `id` — itself, unless a merge absorbed it.
    ///
    /// A [`BackingId`] handed out before a merge stays usable: it resolves to
    /// whatever it was merged into. Nothing a caller stored goes stale.
    pub fn resolve(&self, id: BackingId) -> BackingId {
        BackingId(self.root(id.0))
    }

    /// `name` denotes the same backing as `of` from here on, interning either
    /// if it is new.
    ///
    /// **`of` survives.** The asymmetry is the caller's alias direction, and it
    /// is load-bearing: a reassignment `a = c` makes `a` reach `c`'s storage,
    /// so `c` is the canonical owner and any release filed against `a` is the
    /// one that must go. A symmetric merge would leave which release survives
    /// to the union–find's internal ranking, which is no answer at all.
    pub fn union(&mut self, name: K, of: K) -> Merge {
        let a = self.intern(name).0;
        let b = self.intern(of).0;
        let (ra, rb) = (self.root_compressing(a), self.root_compressing(b));
        if ra == rb {
            return Merge {
                root: BackingId(rb),
                absorbed: None,
            };
        }
        if let Some(slot) = self.parent.get_mut(ra) {
            *slot = rb;
        }
        Merge {
            root: BackingId(rb),
            absorbed: Some(BackingId(ra)),
        }
    }

    /// `name` now denotes **fresh** storage: it is detached from whatever
    /// backing it reached and given one of its own.
    ///
    /// A store to a place is what needs this — `self.f = malloc(...)` makes the
    /// name `self.f` reach a new allocation while the old one lives on under
    /// whatever other names still reach it. Detaching the name rather than
    /// forgetting the backing is the difference between "this storage was
    /// abandoned" and "this storage is gone": the old backing keeps its
    /// identity, so a caller holding a claim against it still resolves.
    pub fn rebind(&mut self, name: K) -> BackingId {
        let i = self.parent.len();
        self.parent.push(i);
        self.of_name.insert(name, i);
        BackingId(i)
    }

    /// The number of backings minted — the dense id space's size.
    pub fn len(&self) -> usize {
        self.parent.len()
    }

    /// `true` when nothing has been interned.
    pub fn is_empty(&self) -> bool {
        self.parent.is_empty()
    }

    /// The root of `i`, without mutating the chain.
    ///
    /// A missing parent entry cannot occur — `intern` is the only writer and it
    /// pushes `parent[i] = i` — and stopping at the last valid hop is the
    /// reading that keeps this total rather than panicking on a state it cannot
    /// be in.
    fn root(&self, mut i: usize) -> usize {
        while let Some(&p) = self.parent.get(i) {
            if p == i {
                return i;
            }
            i = p;
        }
        i
    }

    /// The root of `i`, flattening the chain behind it.
    fn root_compressing(&mut self, i: usize) -> usize {
        let r = self.root(i);
        let mut cur = i;
        while let Some(&p) = self.parent.get(cur) {
            if p == cur {
                break;
            }
            if let Some(slot) = self.parent.get_mut(cur) {
                *slot = r;
            }
            cur = p;
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_intern_is_idempotent_and_mints_in_order() {
        let mut b: Backings<&str> = Backings::new();
        assert_eq!(b.intern("a"), BackingId(0));
        assert_eq!(b.intern("b"), BackingId(1));
        assert_eq!(b.intern("a"), BackingId(0), "a second intern is a lookup");
        assert_eq!(b.len(), 2);
    }

    #[test]
    fn test_find_of_an_unknown_name_is_none() {
        let b: Backings<&str> = Backings::new();
        assert!(b.is_empty());
        assert_eq!(b.find(&"ghost"), None);
    }

    #[test]
    fn test_union_keeps_the_canonical_owner_and_reports_what_it_absorbed() {
        // `a = c` — `a` now reaches `c`'s storage, so `c` survives.
        let mut b: Backings<&str> = Backings::new();
        let a = b.intern("a");
        let c = b.intern("c");
        let m = b.union("a", "c");
        assert_eq!(m.root, c, "the alias target is the canonical owner");
        assert_eq!(m.absorbed, Some(a));
        assert_eq!(b.find(&"a"), Some(c));
        assert_eq!(b.find(&"c"), Some(c));
    }

    #[test]
    fn test_union_of_two_names_already_on_one_backing_absorbs_nothing() {
        let mut b: Backings<&str> = Backings::new();
        b.union("a", "c");
        let again = b.union("a", "c");
        assert_eq!(again.absorbed, None, "a no-op merge must say so");
    }

    #[test]
    fn test_a_chain_of_aliases_collapses_onto_one_backing() {
        // `let b = a; let c = b; let d = c` — four names, one buffer.
        let mut u: Backings<&str> = Backings::new();
        let a = u.intern("a");
        u.union("b", "a");
        u.union("c", "b");
        u.union("d", "c");
        for name in ["a", "b", "c", "d"] {
            assert_eq!(u.find(&name), Some(a), "{name} must reach a's backing");
        }
    }

    #[test]
    fn test_an_id_handed_out_before_a_merge_still_resolves() {
        // A caller may hold an id across a merge; it must not go stale.
        let mut u: Backings<&str> = Backings::new();
        let a = u.intern("a");
        let c = u.intern("c");
        u.union("a", "c");
        assert_eq!(u.resolve(a), c);
        assert_eq!(u.resolve(c), c);
    }

    #[test]
    fn test_rebind_detaches_a_name_without_disturbing_the_backing_it_left() {
        // `let old = self.f; self.f = malloc(...)` — `old` still reaches the
        // abandoned buffer, `self.f` reaches the new one.
        let mut u: Backings<&str> = Backings::new();
        let buffer = u.intern("self.f");
        u.union("old", "self.f");
        assert_eq!(u.find(&"old"), Some(buffer));
        let fresh = u.rebind("self.f");
        assert_ne!(fresh, buffer, "the field names new storage");
        assert_eq!(u.find(&"old"), Some(buffer), "the alias keeps the old one");
        assert_eq!(u.resolve(buffer), buffer, "the abandoned backing stands");
    }

    #[test]
    fn test_union_is_associative_over_every_ordering_of_three_names() {
        // Whatever order the aliases are discovered in, the three names end on
        // one backing — the property a per-producer skip rule cannot state.
        let orders = [
            [("b", "a"), ("c", "b")],
            [("c", "b"), ("b", "a")],
            [("b", "a"), ("c", "a")],
        ];
        for order in orders {
            let mut u: Backings<&str> = Backings::new();
            u.intern("a");
            for (name, of) in order {
                u.union(name, of);
            }
            let root = u.find(&"a").expect("interned");
            assert_eq!(u.find(&"b"), Some(root));
            assert_eq!(u.find(&"c"), Some(root));
        }
    }
}
