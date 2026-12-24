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
//!
//! Exit invariant: two names that have ever been [`Backings::union`]ed report
//! the same [`BackingId`] forever after, and every id ever returned stays
//! valid — a merge changes which id is *current* for a name, never invalidates
//! one already handed out (`resolve` maps any id to the live root).
//!
//! Language-agnostic (R-09): `K` is a caller generic bounded only by
//! `Eq + Hash + Clone`. Nothing here names an Axle type.

use std::collections::HashMap;
use std::hash::Hash;
use std::mem;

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
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Merge {
    /// The identity both names denote from here on.
    pub root: BackingId,
    /// The identity that was absorbed, or `None` when both names already
    /// denoted the same backing (the union was a no-op).
    pub absorbed: Option<BackingId>,
}

/// What a [`Backings::repoint`] did: the backing the name left, the one it
/// joined, and whether leaving emptied the first.
///
/// `left_empty` is reported because it is the moment a backing stops being
/// reachable by any name: whatever was filed against it cannot be
/// emitted through a name, and a caller keeping an emission order needs to be
/// told rather than find out at the end.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Moved {
    /// The backing the name reached before, still intact under its other
    /// names.
    pub left: BackingId,
    /// The backing the name reaches from here on.
    pub joined: BackingId,
    /// `true` when no name reaches `left` any more.
    pub left_empty: bool,
}

/// Union–find over caller names, collapsing every alias onto one backing.
#[derive(Debug, Clone)]
pub struct Backings<K> {
    /// `parent[i]` — the next hop toward `i`'s root; `parent[i] == i` at a root.
    parent: Vec<usize>,
    /// The backing each name was interned into. Never iterated, so a hash map
    /// costs no determinism.
    of_name: HashMap<K, usize>,
    /// The names reaching each backing, kept at the root's index. A backing's
    /// own names stay in the order they joined it; a union appends the absorbed
    /// set after the survivor's, and a rebind or a repoint takes the one name
    /// out. Ordered, so "the first name still reaching this backing" is one
    /// answer and not a hash order.
    members: Vec<Vec<K>>,
}

impl<K> Default for Backings<K> {
    fn default() -> Self {
        Backings {
            parent: Vec::new(),
            of_name: HashMap::new(),
            members: Vec::new(),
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
            None => BackingId(self.mint(name)),
        }
    }

    /// A fresh backing reached by `name` alone, whatever `name` reached before.
    ///
    /// The one place an index is minted, so `parent`, `members` and `of_name`
    /// cannot disagree on how many there are. The caller decides what the
    /// name's previous membership becomes — [`Self::intern`] has none,
    /// [`Self::rebind`] and [`Self::repoint`] take it out of the set it was in
    /// first.
    fn mint(&mut self, name: K) -> usize {
        let i = self.parent.len();
        self.parent.push(i);
        self.members.push(vec![name.clone()]);
        self.of_name.insert(name, i);
        i
    }

    /// Take `name` out of the set of the backing it reaches, answering that
    /// backing — or `None` when the name was never interned.
    fn leave(&mut self, name: &K) -> Option<usize> {
        let i = self.of_name.get(name).copied()?;
        let root = self.root_compressing(i);
        if let Some(set) = self.members.get_mut(root) {
            set.retain(|n| n != name);
        }
        Some(root)
    }

    /// The names reaching `id` — the backing's own names in the order they
    /// joined it, then those of every backing a union absorbed into it. Empty
    /// for a backing no name reaches any more.
    pub fn members(&self, id: BackingId) -> &[K] {
        let root = self.root(id.0);
        self.members.get(root).map_or(&[], Vec::as_slice)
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
        // The absorbed set follows its names onto the survivor, after the
        // survivor's own: the canonical owner's names stay first.
        let moved = self.members.get_mut(ra).map(mem::take).unwrap_or_default();
        if let Some(set) = self.members.get_mut(rb) {
            set.extend(moved);
        }
        Merge {
            root: BackingId(rb),
            absorbed: Some(BackingId(ra)),
        }
    }

    /// `name` reaches `of`'s storage from here on — **alone**. Every other
    /// name that reached `name`'s previous backing keeps reaching it.
    ///
    /// The reassignment, where [`Self::union`] is the declaration. `a = c`
    /// makes `a` reach `c`'s storage and changes nothing about `b`, which read
    /// `a` earlier and still names the buffer `a` had; a union would carry
    /// `b` along, and the old buffer would answer every later question with
    /// the new one's facts. Reported rather than absorbed: whether the old
    /// backing is now reached by nobody is the caller's business, because a
    /// release filed against it has to go somewhere.
    pub fn repoint(&mut self, name: K, of: K) -> Moved {
        let Some(left) = self.leave(&name) else {
            // A name never seen left nothing behind: it simply starts reaching
            // `of`'s storage. Minting a backing for "where it was" would put
            // storage no name ever reached on the floor.
            let joined = self.intern(of).0;
            self.attach(name, joined);
            return Moved {
                left: BackingId(joined),
                joined: BackingId(joined),
                left_empty: false,
            };
        };
        let joined = self.intern(of).0;
        if left == joined {
            // Reassigning a name to a backing it already reached is a no-op
            // in machine terms: the name stays a member, appended last, so the
            // member order (which picks the successor) is not restored.
            if let Some(set) = self.members.get_mut(left) {
                set.push(name);
            }
            return Moved {
                left: BackingId(left),
                joined: BackingId(joined),
                left_empty: false,
            };
        }
        self.attach(name, joined);
        Moved {
            left: BackingId(left),
            joined: BackingId(joined),
            left_empty: self.members.get(left).is_none_or(Vec::is_empty),
        }
    }

    /// `name` reaches the backing `id` from here on, alone: [`Self::repoint`]
    /// for a caller that holds the backing rather than a name of it.
    pub fn settle(&mut self, name: K, id: BackingId) {
        let _ = self.leave(&name);
        let joined = self.resolve(id).0;
        self.attach(name, joined);
    }

    /// Give `name` a fresh index hung under the `joined` root, as one more of
    /// its names.
    ///
    /// Fresh because the name's old index may have names chained beneath it, and
    /// re-parenting it would drag them along — exactly what a repoint must not
    /// do.
    fn attach(&mut self, name: K, joined: usize) {
        let j = self.mint(name.clone());
        if let Some(set) = self.members.get_mut(j) {
            set.clear();
        }
        if let Some(slot) = self.parent.get_mut(j) {
            *slot = joined;
        }
        if let Some(set) = self.members.get_mut(joined) {
            set.push(name);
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
        let _ = self.leave(&name);
        BackingId(self.mint(name))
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
    /// A missing parent entry cannot occur — [`Self::intern`] is the only
    /// writer and it pushes `parent[i] = i` — and stopping at the last valid
    /// hop is the reading that keeps this total rather than panicking on a
    /// state it cannot be in.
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
        let _ = b.union("a", "c");
        let again = b.union("a", "c");
        assert_eq!(again.absorbed, None, "a no-op merge must say so");
    }

    #[test]
    fn test_a_chain_of_aliases_collapses_onto_one_backing() {
        // `let b = a; let c = b; let d = c` — four names, one buffer.
        let mut u: Backings<&str> = Backings::new();
        let a = u.intern("a");
        let _ = u.union("b", "a");
        let _ = u.union("c", "b");
        let _ = u.union("d", "c");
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
        let _ = u.union("a", "c");
        assert_eq!(u.resolve(a), c);
        assert_eq!(u.resolve(c), c);
    }

    #[test]
    fn test_rebind_detaches_a_name_without_disturbing_the_backing_it_left() {
        // `let old = self.f; self.f = malloc(...)` — `old` still reaches the
        // abandoned buffer, `self.f` reaches the new one.
        let mut u: Backings<&str> = Backings::new();
        let buffer = u.intern("self.f");
        let _ = u.union("old", "self.f");
        assert_eq!(u.find(&"old"), Some(buffer));
        let fresh = u.rebind("self.f");
        assert_ne!(fresh, buffer, "the field names new storage");
        assert_eq!(u.find(&"old"), Some(buffer), "the alias keeps the old one");
        assert_eq!(u.resolve(buffer), buffer, "the abandoned backing stands");
    }

    #[test]
    fn test_members_follow_a_union_and_leave_on_a_rebind() {
        let mut u: Backings<&str> = Backings::new();
        let a = u.intern("a");
        let _ = u.union("b", "a");
        assert_eq!(u.members(a), &["a", "b"], "the survivor's names come first");
        let fresh = u.rebind("b");
        assert_eq!(u.members(a), &["a"], "a rebound name left its old set");
        assert_eq!(u.members(fresh), &["b"]);
    }

    /// `let a = malloc(); let b = a; let c = malloc(); a = c;` — the shape
    /// where a union answered the wrong question: `b` still names the first
    /// buffer, and only `a` moved.
    #[test]
    fn test_repoint_moves_one_name_and_leaves_its_aliases_behind() {
        let mut u: Backings<&str> = Backings::new();
        let b0 = u.intern("a");
        let _ = u.union("b", "a");
        let bc = u.intern("c");
        let r = u.repoint("a", "c");
        assert_eq!(r.left, b0);
        assert_eq!(r.joined, bc);
        assert!(!r.left_empty, "`b` still reaches the old buffer");
        assert_eq!(u.find(&"b"), Some(b0));
        assert_eq!(u.find(&"a"), Some(bc));
        assert_eq!(u.members(b0), &["b"]);
        assert_eq!(u.members(bc), &["c", "a"]);
    }

    #[test]
    fn test_repoint_of_the_last_name_reports_the_backing_empty() {
        let mut u: Backings<&str> = Backings::new();
        let b0 = u.intern("a");
        u.intern("c");
        let r = u.repoint("a", "c");
        assert_eq!(r.left, b0);
        assert!(r.left_empty, "nothing reaches the old buffer any more");
        assert!(u.members(b0).is_empty());
        assert_eq!(
            u.resolve(b0),
            b0,
            "the abandoned backing keeps its identity"
        );
    }

    #[test]
    fn test_repoint_onto_the_same_backing_changes_nothing() {
        let mut u: Backings<&str> = Backings::new();
        let a = u.intern("a");
        let _ = u.union("b", "a");
        let r = u.repoint("b", "a");
        assert_eq!((r.left, r.joined, r.left_empty), (a, a, false));
        assert_eq!(u.members(a), &["a", "b"]);
    }

    #[test]
    fn test_repoint_does_not_drag_a_chain_hanging_under_the_name() {
        // `let b = a; let c = b;` chains c -> b -> a; repointing `b` must leave
        // `c` on `a`'s backing.
        let mut u: Backings<&str> = Backings::new();
        let a = u.intern("a");
        let _ = u.union("b", "a");
        let _ = u.union("c", "b");
        let d = u.intern("d");
        let r = u.repoint("b", "d");
        assert_eq!(r.joined, d);
        assert_eq!(u.find(&"c"), Some(a), "`c` was not carried along");
        assert_eq!(u.find(&"b"), Some(d));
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
                let _ = u.union(name, of);
            }
            let root = u.find(&"a").expect("interned");
            assert_eq!(u.find(&"b"), Some(root));
            assert_eq!(u.find(&"c"), Some(root));
        }
    }

    #[test]
    fn test_intern_of_an_absorbed_name_answers_the_live_root() {
        let mut u: Backings<&str> = Backings::new();
        let a = u.intern("a");
        let _ = u.union("b", "a");
        assert_eq!(
            u.intern("b"),
            a,
            "an alias's own slot is absorbed, so its lookup answers the root"
        );
    }

    #[test]
    fn test_repeated_union_of_the_same_pair_keeps_one_member_per_name() {
        let mut u: Backings<&str> = Backings::new();
        let a = u.intern("a");
        let _ = u.union("b", "a");
        let _ = u.union("b", "a");
        assert_eq!(u.members(a), &["a", "b"]);
    }

    #[test]
    fn test_queries_on_a_backing_id_nobody_minted_are_total() {
        let mut u: Backings<&str> = Backings::new();
        u.intern("a");
        let ghost = BackingId(9);
        assert!(u.members(ghost).is_empty());
        assert_eq!(
            u.resolve(ghost),
            ghost,
            "an id no name reaches is its own root"
        );
    }

    #[test]
    fn test_len_grows_once_per_new_name_and_never_on_a_merge() {
        let mut u: Backings<&str> = Backings::new();
        u.intern("a");
        u.intern("c");
        assert_eq!(u.len(), 2);
        let _ = u.union("b", "a");
        assert_eq!(u.len(), 3, "the new name mints its own index");
        let _ = u.union("b", "c");
        assert_eq!(u.len(), 3, "a merge mints nothing");
        u.rebind("b");
        assert_eq!(u.len(), 4, "a rebind mints the fresh backing");
    }

    #[test]
    fn test_a_rebound_name_draws_later_aliases_onto_its_fresh_backing() {
        let mut u: Backings<&str> = Backings::new();
        u.intern("self.f");
        let fresh = u.rebind("self.f");
        let _ = u.union("alias", "self.f");
        assert_eq!(u.find(&"alias"), Some(fresh));
    }

    #[test]
    fn test_a_chain_built_against_the_grain_resolves_to_its_surviving_root() {
        // Each union absorbs the earlier name into the later one, so every hop
        // of the chain points forward and a lookup must walk all of them.
        let mut u: Backings<&str> = Backings::new();
        let names = ["a", "b", "c", "d", "e"];
        for name in names {
            u.intern(name);
        }
        for pair in names.windows(2) {
            let _ = u.union(pair[0], pair[1]);
        }
        let survivor = u.find(&"e").expect("interned");
        for name in names {
            assert_eq!(
                u.find(&name),
                Some(survivor),
                "{name} must reach the last survivor"
            );
        }
    }

    /// A name repointed for the first time, from nothing, left no backing
    /// behind, so none is minted for it to have left.
    #[test]
    fn test_repoint_of_an_unknown_name_mints_no_backing_to_leave() {
        let mut u: Backings<&str> = Backings::new();
        let target = u.intern("c");
        let before = u.len();
        let r = u.repoint("z", "c");
        assert_eq!(r.left, r.joined, "a name never seen left nothing behind");
        assert!(!r.left_empty, "the backing it joined keeps its own name");
        assert_eq!(
            u.len(),
            before + 1,
            "one index for the name, no placeholder"
        );
        assert_eq!(u.find(&"z"), Some(target));
        assert_eq!(u.members(target), &["c", "z"]);
    }

    #[test]
    fn test_repoint_back_onto_the_first_backing_rejoins_its_aliases() {
        let mut u: Backings<&str> = Backings::new();
        let a = u.intern("a");
        let _ = u.union("b", "a");
        let _ = u.repoint("b", "c");
        let _ = u.repoint("b", "a");
        assert_eq!(u.find(&"b"), Some(a));
        assert_eq!(u.members(a), &["a", "b"]);
    }
}
