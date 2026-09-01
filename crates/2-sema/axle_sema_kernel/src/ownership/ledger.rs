//! One backing, one release — the exactly-once discipline as a data
//! structure instead of a convention.
//!
//! # Role
//!
//! Cleanup insertion is many independent producers deciding, each on its own
//! evidence, that some storage owes a release: a scope exit, a class's field
//! teardown, a reassignment reclaim, a user's explicit free, a move into a
//! callee. A double free is two of them deciding it about the **same**
//! storage. The usual defence is a skip set per producer pair — "an explicitly
//! freed local must not also get a scope-exit drop", "a moved-out local must
//! not also get a `DropOwnedObject`" — and it fails the same way every time: a
//! new producer is one skip set short, and nothing says so. Nothing goes red;
//! the program double-frees.
//!
//! [`ReleaseLedger`] inverts that. A release is **filed against the backing**,
//! never against a spelling, and the ledger is the only place a filing lives.
//! Filing a second release on a backing that already has one returns
//! [`Claim::Held`] — the second release is not created, so it cannot be
//! emitted, and the caller is told rather than silently obeyed. Aliasing two
//! names ([`ReleaseLedger::alias`]) collapses them onto one backing, so every
//! filing and every withholding that applied to either applies to both from
//! then on, retroactively and in advance.
//!
//! # The first link: a release is filed against an acquisition
//!
//! Identity says which names reach one storage and arity says it is released
//! once. Neither says the storage is this body's to release at all. A name a
//! producer mints for a value it did not obtain — the result of a call whose
//! body hands back a field of its receiver — reaches a backing nothing else
//! names, and a ledger that grants the first claim on any unclaimed backing
//! grants that one: the object's own buffer, freed by its caller. That was not
//! a missing alias; it was a release with no acquisition behind it.
//!
//! So a backing carries an [`Origin`] — how this body came to hold the storage
//! — and [`ReleaseLedger::claim`] grants nothing on a backing that has none.
//! [`Origin::Acquired`] is storage this body obtained: an allocation made here,
//! a call proven to hand back a fresh value, an `own` parameter transferred in.
//! [`Origin::Held`] is storage another owner releases — a field or element of a
//! container, reached through a projection — which a name here may reach and
//! may hand on, but never releases itself. A producer states the origin when it
//! declares the name ([`ReleaseLedger::originate`]); a claim on a backing with
//! no stated origin is [`Claim::Unproven`], and no release is filed. That is the
//! gate every producer passes through, so a producer that forgets the question
//! gets the refusal rather than the double free.
//!
//! # The four answers, and why they are four
//!
//! * [`Claim::Granted`] — this name is the releaser. Exactly one name per
//!   backing ever gets this.
//! * [`Claim::Held`] — the backing already has a releaser. Not an error: it is
//!   the answer an alias should get, and the whole point is that the caller
//!   need not have known it was an alias.
//! * [`Claim::Withheld`] — the storage is released by something outside the
//!   ledger's reach (a user's own `free`, a move into a callee, a transition
//!   that consumes the operand). No release is filed, and a later
//!   [`ReleaseLedger::claim`] on the same backing keeps getting this answer,
//!   whichever order the two facts were discovered in.
//! * [`Claim::Unproven`] — nobody said how this body obtained the storage. No
//!   release is filed, which leaks where it cannot prove and never frees what
//!   it cannot prove it holds. The one answer of the four that names a
//!   *missing fact* rather than a decision, and [`ReleaseLedger::unproven`]
//!   enumerates it so the fact can be supplied.
//!
//! # Declaration and reassignment are two operations
//!
//! `let b = a` makes `b` a second name for `a`'s storage: [`ReleaseLedger::alias`]
//! merges the two, and every name already collapsed onto `a` comes along, which
//! is right. `a = c` makes `a` — and only `a` — reach `c`'s storage; `b` still
//! names the buffer `a` held. A union there carries `b` onto `c`'s backing, and
//! from then on every question about the old buffer is answered with the new
//! one's facts, while nobody releases the old one. [`ReleaseLedger::repoint`] is
//! the reassignment: it moves one name, and when that name held the backing's
//! release the release passes to the first name still reaching it, reported as
//! [`Repointed::successor`] so the consumer can emit it where that name lives.
//!
//! # The ceiling, and the floor
//!
//! Those three answers bound a backing at **at most one** release: the
//! ceiling, and the direction that corrupts. They say nothing about a backing
//! that gets **none** — the direction that leaks, and the one no per-producer
//! check can see, because the failure is that no producer ran.
//!
//! [`ResourceState`] names that state ([`ResourceState::Unaccounted`]) instead
//! of leaving it as the absence of two lookups, and [`ReleaseLedger::unaccounted`]
//! enumerates it. A deliberate leak is not in it: a producer that means to
//! leave storage alone [`ReleaseLedger::withhold`]s it, which is a decision and
//! is recorded as one. What remains is storage nobody decided about — which is
//! what a forgotten release actually is.
//!
//! A withholding carries the caller's **reason** (`R`), because not every
//! producer treats every reason alike: a discipline that is exactly-*balanced*
//! rather than exactly-*once* keeps its release through a move — the callee
//! borrows — and drops it only when the storage was genuinely consumed.
//! [`ReleaseLedger::withheld_reason`] is how that distinction is asked, so it
//! stays data on the backing instead of a second set beside the ledger.
//!
//! # Filed with the plan, at the allocation
//!
//! A claim carries the **release plan** the allocation determines — the tier,
//! the header, the per-element disposition. Filing the plan where the backing
//! is declared is what keeps the free synchronised with the alloc: a consumer
//! that reads the plan back off the ledger cannot pick a shape from the type
//! at emit time and disagree with what was allocated.
//!
//! # What it does not own
//!
//! *Order.* Releases fire in a caller's own order (LIFO within a scope, before
//! a `return`, at a `break`). The ledger answers *whether* and *what*, never
//! *when*: a structure that owned both would have to model scopes, and scoping
//! is the caller's language.
//!
//! Language-agnostic (L0, R-09): `K` (the name) and `P` (the plan) are caller
//! generics. Nothing here names an Axle type.

use std::collections::BTreeMap;
use std::hash::Hash;

use super::backing::{BackingId, Backings};

/// How this body came to hold a backing's storage — the fact a release is
/// filed against.
///
/// Two arms and not a boolean, because "not acquired here" is two different
/// things: storage another owner releases, which a name here may still reach
/// and hand on, and storage nobody has said anything about. The first is an
/// origin; the second is its absence, and [`Claim::Unproven`] is what its
/// absence answers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    /// Obtained by this body: an allocation made here, a call proven to hand
    /// back a fresh value, a parameter transferred in. The one origin a
    /// release may be granted against.
    Acquired,
    /// Reached through a container that owns it — a field, an element. The
    /// container's teardown releases it; a name here may claim it only to say
    /// so ([`ReleaseLedger::claim`] with a plan that emits nothing), which is
    /// what lets a later alias be told it is second.
    Held,
}

/// The answer to a request to release a backing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Claim {
    /// Filed: the requesting name is the one release this backing will get.
    Granted(BackingId),
    /// Refused: a release is already filed against this backing. The
    /// requesting name is an alias of one that got there first.
    Held(BackingId),
    /// Refused: the backing is released outside the ledger
    /// ([`ReleaseLedger::withhold`]).
    Withheld(BackingId),
    /// Refused: nobody stated how this body obtained the storage
    /// ([`ReleaseLedger::originate`] was never called on any name reaching it).
    /// A release granted here would be a free of storage this body may not
    /// hold, so none is filed; the plan is recorded, as for every refusal.
    Unproven(BackingId),
}

impl Claim {
    /// The backing the request was about, whatever the verdict.
    pub fn backing(self) -> BackingId {
        match self {
            Claim::Granted(b) | Claim::Held(b) | Claim::Withheld(b) | Claim::Unproven(b) => b,
        }
    }

    /// The backing when the claim was filed, `None` otherwise — the shape a
    /// caller that only proceeds on success wants.
    pub fn granted(self) -> Option<BackingId> {
        match self {
            Claim::Granted(b) => Some(b),
            Claim::Held(_) | Claim::Withheld(_) | Claim::Unproven(_) => None,
        }
    }

    /// `true` when this call filed the release.
    pub fn is_granted(self) -> bool {
        matches!(self, Claim::Granted(_))
    }
}

/// What an operation did to a release that was already filed.
///
/// Reported rather than absorbed: dropping a filing is the moment a double
/// free would otherwise have been created, and a caller keeping its own
/// side table keyed on the name needs to know which name stopped being a
/// releaser.
///
/// `#[must_use]` for that exact reason. `join_backing` dropped this value and
/// left a revoked releaser on its emission stack, which freed the storage a
/// hand-written `free` had already returned to the allocator.
#[must_use]
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Displaced<K> {
    /// The backing the operation left in place.
    pub backing: BackingId,
    /// The name whose filed release was dropped, when one was. `None` when
    /// nothing was filed, which is the ordinary case.
    pub superseded: Option<K>,
}

/// What a [`ReleaseLedger::repoint`] did to the release the moved name held.
///
/// `#[must_use]` for the same reason [`Displaced`] is: the name that moved may
/// have been the one emitting a backing's release, and the release did not
/// move with it. It passed to `successor`, who must now be registered to emit
/// it where *that* name lives — or, when no name reaches the backing any
/// more, it was withdrawn and the storage is `abandoned`, which a consumer
/// that keeps an emission order has to hear about.
#[must_use]
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Repointed<K> {
    /// The backing the name reached before, still intact under its other
    /// names.
    pub left: BackingId,
    /// The backing the name reaches from here on.
    pub joined: BackingId,
    /// The name the release of `left` passed to, when the moved name held it
    /// and another name still reaches `left`.
    pub successor: Option<K>,
    /// `left`, when no name reaches it any more. Its filing, if any, was
    /// withdrawn: a release nothing can name is a release nothing can emit.
    pub abandoned: Option<BackingId>,
}

/// The exactly-once release registry. See the module documentation.
///
/// # Invariant
///
/// A backing is **never both filed and withheld**. `withhold` drops any
/// filing, `claim` refuses on a withheld backing, and `alias` propagates the
/// withholding to the merged backing — so the three operations cannot produce
/// a state in which two answers to "who releases this" are both live.
pub struct ReleaseLedger<K, P, R = ()> {
    pub(super) backings: Backings<K>,
    /// The **shape** of the storage behind each backing, keyed on its dense
    /// index. Separate from `filed` because it answers a different question:
    /// `filed` says *who releases this*, `plans` says *what the release looks
    /// like*, and only the first has an answer that can be "nobody".
    ///
    /// It therefore survives a withholding. A buffer the author frees by hand
    /// is withheld before the walk begins, and that `free(a)` is the only
    /// release it will get — it must still aim at the `[capacity|length]` base
    /// and use the tier's own deallocator, exactly as the scope-exit drop
    /// would have. Dropping the plan with the filing is what forced the
    /// consumer to keep a second table of its own, and two tables written at
    /// one site is the drift this structure exists to remove.
    pub(super) plans: BTreeMap<usize, P>,
    /// The name that owes each backing's release. A `BTreeMap`, not a hash map:
    /// [`ReleaseLedger::claims`] iterates it, and a compiler's output must not
    /// depend on hash order.
    pub(super) filed: BTreeMap<usize, K>,
    /// The backings released outside the ledger, each with the caller's reason.
    pub(super) withheld: BTreeMap<usize, R>,
    /// How this body obtained each backing's storage, keyed on its dense
    /// index. A backing absent here has no stated origin, and no claim on it
    /// is granted: this is the first link, and the other three maps hang off
    /// it.
    pub(super) origins: BTreeMap<usize, Origin>,
}

impl<K, P, R> Default for ReleaseLedger<K, P, R> {
    fn default() -> Self {
        ReleaseLedger {
            backings: Backings::default(),
            plans: BTreeMap::new(),
            filed: BTreeMap::new(),
            withheld: BTreeMap::new(),
            origins: BTreeMap::new(),
        }
    }
}

impl<K: Eq + Hash + Clone, P, R> ReleaseLedger<K, P, R> {
    /// An empty ledger: no name, no backing, no filing.
    pub fn new() -> Self {
        Self::default()
    }

    /// `name` denotes a backing of its own. Idempotent: a name already known
    /// keeps the backing it reaches, merged or not.
    ///
    /// Says nothing about where the storage came from — a declared backing
    /// with no [`Self::originate`] refuses every claim as
    /// [`Claim::Unproven`]. That is deliberate: naming storage and vouching
    /// for it are two acts, and the producer that can do the first is not
    /// always the one that can do the second.
    pub fn declare(&mut self, name: K) -> BackingId {
        self.backings.intern(name)
    }

    /// State how this body obtained the storage `name` reaches — the fact a
    /// later [`Self::claim`] is granted against.
    ///
    /// First writer wins: an origin is a property of the storage, and the
    /// producer that declared the name is the one that saw it acquired. A
    /// later, different answer about the same backing is a producer that
    /// mistook an alias for a fresh value, and the first answer is the one
    /// that stands — as for the plan and the withholding.
    pub fn originate(&mut self, name: K, origin: Origin) -> BackingId {
        let backing = self.backings.intern(name);
        self.origins.entry(backing.index()).or_insert(origin);
        backing
    }

    /// How this body obtained the storage `name` reaches, or `None` when no
    /// producer said — the state [`Claim::Unproven`] reports.
    pub fn origin(&self, name: &K) -> Option<Origin> {
        let backing = self.backings.find(name)?;
        self.origins.get(&backing.index()).copied()
    }

    /// `name` reaches the same storage as `of` from here on.
    ///
    /// `of` is the canonical owner and keeps its filing; a release filed
    /// against `name` is dropped and reported. The direction matters and is
    /// the caller's: `a = c` makes `a` reach `c`'s storage, so `c` releases it.
    ///
    /// A withholding on either side becomes a withholding of the merged
    /// backing — storage released elsewhere is a property of the storage, and
    /// it does not stop being true because a second name reached it.
    pub fn alias(&mut self, name: K, of: K) -> Displaced<K> {
        let merge = self.backings.union(name, of);
        let root = merge.root.index();
        let mut superseded = None;

        if let Some(absorbed) = merge.absorbed {
            let idx = absorbed.index();
            // The shape of the storage follows it onto the merged backing. The
            // root's own plan stands when it has one — the same "first answer
            // wins" the filing and the withholding follow.
            if let Some(plan) = self.plans.remove(&idx) {
                self.plans.entry(root).or_insert(plan);
            }
            // So does its origin: two names on one storage were acquired the
            // one way, and the canonical owner's answer stands when it has one.
            if let Some(origin) = self.origins.remove(&idx) {
                self.origins.entry(root).or_insert(origin);
            }
            if let Some(reason) = self.withheld.remove(&idx) {
                // A root already withheld keeps its own reason: the first
                // answer to "who releases this" is the one that stands.
                self.withheld.entry(root).or_insert(reason);
                superseded = self.filed.remove(&root);
            } else if let Some(by) = self.filed.remove(&idx) {
                if self.filed.contains_key(&root) || self.withheld.contains_key(&root) {
                    superseded = Some(by);
                } else {
                    self.filed.insert(root, by);
                }
            }
        }
        Displaced {
            backing: merge.root,
            superseded,
        }
    }

    /// File the one release this backing will get, carrying the `plan` the
    /// allocation determines.
    ///
    /// The second call on a backing does not file a second release — it
    /// returns [`Claim::Held`]. That refusal is the whole mechanism: a producer
    /// that fails to recognise an alias no longer creates a double free, it
    /// merely learns it was second.
    ///
    /// The **plan is recorded whatever the verdict is**, first writer winning.
    /// It describes the storage, not the releaser, so it is as true of a
    /// backing somebody else releases as of one this filing wins — and the
    /// consumer that performs that other release needs it exactly as much.
    ///
    /// A withholding answers first: it is a decision about the storage —
    /// somebody else releases it, for a stated reason the consumer may need
    /// to read — and a decision outranks a missing fact. Then the gate: a
    /// backing with no stated [`Origin`] is refused as [`Claim::Unproven`]
    /// before any filing is considered, so a backing is never both filed and
    /// unproven.
    pub fn claim(&mut self, name: K, plan: P) -> Claim {
        let backing = self.backings.intern(name.clone());
        let idx = backing.index();
        self.plans.entry(idx).or_insert(plan);
        if self.withheld.contains_key(&idx) {
            return Claim::Withheld(backing);
        }
        if !self.origins.contains_key(&idx) {
            return Claim::Unproven(backing);
        }
        if self.filed.contains_key(&idx) {
            return Claim::Held(backing);
        }
        self.filed.insert(idx, name);
        Claim::Granted(backing)
    }

    /// This storage is released by something outside the ledger — a user's own
    /// `free`, a move into a callee that takes ownership, a transition that
    /// consumes the operand.
    ///
    /// Sticky and order-independent: any filing is dropped, and a later
    /// [`Self::claim`] on the same backing returns [`Claim::Withheld`]. That is
    /// what lets a pre-walk record the fact before the walk that would file
    /// the release, or after it, with the same result.
    ///
    /// The plan is **not** dropped. Who releases the storage changed; the
    /// storage did not, and whoever does release it needs the same shape.
    pub fn withhold(&mut self, name: K, reason: R) -> Displaced<K> {
        let backing = self.backings.intern(name);
        let idx = backing.index();
        let superseded = self.filed.remove(&idx);
        self.withheld.entry(idx).or_insert(reason);
        Displaced {
            backing,
            superseded,
        }
    }

    /// Retract the filing on `name`'s backing **without** claiming the storage
    /// is released elsewhere. `true` when there was one to retract.
    ///
    /// Distinct from [`Self::withhold`] on purpose: a retraction says "this
    /// scope no longer owes a release" (the allocation was promoted off the
    /// heap, the whole owned graph was elided), and leaves the backing open for
    /// another producer to claim. A withholding says "someone else already
    /// releases it" and closes it for good.
    ///
    /// The plan stays, for the same reason it survives a withholding: the
    /// storage is unchanged, and the producer that claims next describes the
    /// same allocation.
    pub fn withdraw(&mut self, name: &K) -> bool {
        match self.backings.find(name) {
            Some(backing) => self.filed.remove(&backing.index()).is_some(),
            None => false,
        }
    }

    /// `name` now denotes **fresh** storage, leaving the backing it reached
    /// intact under whatever other names still reach it.
    ///
    /// The operation a store to a place calls for: after `self.f = malloc(...)`
    /// the field names a new allocation, and the old one is abandoned — still
    /// there, still filed the way it was, but no longer reachable through that
    /// name. A caller that wants the abandoned storage released by one of its
    /// surviving aliases [`Self::withdraw`]s the old filing **before** rebinding
    /// (while the name still resolves to it) and claims it under the alias.
    pub fn rebind(&mut self, name: K) -> BackingId {
        self.backings.rebind(name)
    }

    /// `name` reaches `of`'s storage from here on, and every other name that
    /// reached `name`'s previous backing keeps reaching it — the reassignment,
    /// where [`Self::alias`] is the declaration.
    ///
    /// The release does not travel with the name. When `name` held its old
    /// backing's release, that backing still exists under its other names and
    /// still owes exactly one release: it passes to the first name still
    /// reaching it, reported as [`Repointed::successor`] so the consumer can
    /// emit it where that name lives. When no name is left, the filing is
    /// withdrawn — a release nothing names is a release nothing emits — and the
    /// backing is reported [`Repointed::abandoned`]: still declared, still
    /// carrying its plan and origin, and unaccounted from here on.
    ///
    /// The joined backing is untouched: its releaser, its plan, its origin and
    /// its withholding all stand. `name` merely becomes one more of its names.
    pub fn repoint(&mut self, name: K, of: K) -> Repointed<K> {
        let moved = self.backings.repoint(name.clone(), of);
        let left = moved.left.index();
        let mut successor = None;
        if moved.left != moved.joined && self.filed.get(&left) == Some(&name) {
            self.filed.remove(&left);
            if let Some(next) = self.backings.members(moved.left).first().cloned() {
                self.filed.insert(left, next.clone());
                successor = Some(next);
            }
        }
        Repointed {
            left: moved.left,
            joined: moved.joined,
            successor,
            abandoned: moved.left_empty.then_some(moved.left),
        }
    }

    /// The backing `name` reaches, or `None` when it was never seen.
    pub fn backing_of(&self, name: &K) -> Option<BackingId> {
        self.backings.find(name)
    }

    /// The shape of the storage `name` reaches, whoever releases it — and
    /// whether or not anybody does.
    pub fn plan(&self, name: &K) -> Option<&P> {
        let backing = self.backings.find(name)?;
        self.plans.get(&backing.index())
    }

    /// The name that holds the release of `name`'s backing — `name` itself
    /// when it was the one granted, the canonical owner when it is an alias.
    pub fn holder(&self, name: &K) -> Option<&K> {
        let backing = self.backings.find(name)?;
        self.filed.get(&backing.index())
    }

    /// `true` when this backing is released outside the ledger.
    pub fn is_withheld(&self, name: &K) -> bool {
        self.withheld_reason(name).is_some()
    }

    /// Why this backing is released outside the ledger, `None` when it is not.
    ///
    /// The reason is the caller's, and it exists because "released elsewhere"
    /// is not one fact: a producer whose discipline is exactly-balanced rather
    /// than exactly-once keeps its release through a move and drops it only
    /// through a genuine consumption. Asking the reason is how that producer
    /// stays on the ledger instead of keeping a set of its own beside it.
    pub fn withheld_reason(&self, name: &K) -> Option<&R> {
        let backing = self.backings.find(name)?;
        self.withheld.get(&backing.index())
    }

    /// `true` when `name` is the name that holds its backing's release — the
    /// question "do I emit a release here", asked by the one producer entitled
    /// to a yes.
    pub fn holds_release(&self, name: &K) -> bool {
        match (self.backings.find(name), self.holder(name)) {
            (Some(_), Some(by)) => by == name,
            _ => false,
        }
    }

    /// Every filed release with the shape it takes, in the order its backing
    /// was first declared.
    ///
    /// At most one entry per backing, by construction — which is the property
    /// the whole structure exists to make true rather than to check. Every
    /// filing has a plan for the same reason: [`Self::claim`] records one
    /// before it files, and nothing else files.
    pub fn claims(&self) -> impl Iterator<Item = (&K, &P)> {
        self.filed
            .iter()
            .filter_map(|(idx, by)| Some((by, self.plans.get(idx)?)))
    }

    /// The number of filed releases.
    pub fn len(&self) -> usize {
        self.filed.len()
    }

    /// `true` when nothing is filed.
    pub fn is_empty(&self) -> bool {
        self.filed.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A release plan stand-in — the kernel never inspects one.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    struct Plan(u8);

    /// A withholding reason stand-in. Two variants, because the reason exists
    /// precisely so a producer can tell them apart: a discipline that is
    /// exactly-balanced keeps its release through a move and drops it only
    /// through a genuine consumption, so it asks *why* rather than *whether*.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Why {
        MovedOut,
        Consumed,
    }

    type L = ReleaseLedger<&'static str, Plan>;

    /// A claim on storage this body acquired — the ordinary shape, spelled
    /// once so the tests below read as they did before the origin became the
    /// first link.
    fn claim<R>(
        l: &mut ReleaseLedger<&'static str, Plan, R>,
        name: &'static str,
        plan: Plan,
    ) -> Claim {
        l.originate(name, Origin::Acquired);
        ReleaseLedger::claim(l, name, plan)
    }

    #[test]
    fn test_a_second_claim_on_one_backing_is_refused_not_filed() {
        let mut l = L::new();
        assert_eq!(claim(&mut l, "a", Plan(1)), Claim::Granted(BackingId(0)));
        assert_eq!(claim(&mut l, "a", Plan(2)), Claim::Held(BackingId(0)));
        assert_eq!(l.len(), 1, "the refused claim must not be filed");
        assert_eq!(l.plan(&"a"), Some(&Plan(1)), "the first plan stands");
    }

    #[test]
    fn test_an_alias_of_a_claimed_backing_is_told_it_is_second() {
        // `let b = a` — one buffer, two names. The producer that files against
        // `b` need not have recognised the alias.
        let mut l = L::new();
        claim(&mut l, "a", Plan(1));
        let _ = l.alias("b", "a");
        assert!(matches!(claim(&mut l, "b", Plan(2)), Claim::Held(_)));
        assert_eq!(l.len(), 1);
        assert!(l.holds_release(&"a"));
        assert!(!l.holds_release(&"b"), "the alias releases nothing");
    }

    #[test]
    fn test_aliasing_after_both_claimed_keeps_the_canonical_owner() {
        // The two producers each filed before the alias was known — the case a
        // skip set discovers too late. The merge drops one, and says which.
        let mut l = L::new();
        claim(&mut l, "a", Plan(1));
        claim(&mut l, "c", Plan(2));
        let d = l.alias("a", "c");
        assert_eq!(d.superseded, Some("a"), "the alias source loses its filing");
        assert_eq!(l.len(), 1);
        assert_eq!(
            l.plan(&"a"),
            Some(&Plan(2)),
            "c's plan releases the shared backing"
        );
        assert!(l.holds_release(&"c"));
    }

    #[test]
    fn test_aliasing_moves_a_lone_filing_onto_the_merged_backing() {
        // Only the absorbed side had filed: the release survives, re-keyed.
        let mut l = L::new();
        claim(&mut l, "a", Plan(1));
        l.declare("c");
        let _ = l.alias("a", "c");
        assert_eq!(l.len(), 1);
        assert_eq!(l.plan(&"c"), Some(&Plan(1)));
        assert!(l.holds_release(&"a"), "the filer keeps holding it");
    }

    #[test]
    fn test_withholding_refuses_a_later_claim_and_drops_an_earlier_one() {
        // Order-independence is the point: a pre-walk may record the user's
        // own `free` before or after the walk that would file the scope-exit
        // release, with the same result.
        let mut before = L::new();
        let _ = before.withhold("a", ());
        assert!(matches!(before.claim("a", Plan(1)), Claim::Withheld(_)));
        assert!(before.is_empty());

        let mut after = L::new();
        claim(&mut after, "a", Plan(1));
        let d = after.withhold("a", ());
        assert_eq!(d.superseded, Some("a"));
        assert!(after.is_empty());
    }

    #[test]
    fn test_a_withholding_reaches_every_name_of_the_backing() {
        // `free(a); let b = a;` — `b` inherits the fact, whichever order the
        // two are discovered in.
        let mut l = L::new();
        let _ = l.withhold("a", ());
        let _ = l.alias("b", "a");
        assert!(l.is_withheld(&"b"));
        assert!(matches!(claim(&mut l, "b", Plan(1)), Claim::Withheld(_)));

        let mut other = L::new();
        claim(&mut other, "c", Plan(1));
        let _ = other.withhold("d", ());
        // `c = d` — d's storage is released elsewhere, so c's filing must go.
        let displaced = other.alias("d", "c");
        assert_eq!(displaced.superseded, Some("c"));
        assert!(other.is_empty());
        assert!(other.is_withheld(&"c"));
    }

    #[test]
    fn test_a_withholding_carries_its_reason_to_every_name_of_the_backing() {
        // Not every producer treats every reason alike: one whose discipline is
        // exactly-balanced keeps its release through a move and drops it only
        // through a genuine consumption, so it asks *why* rather than *whether*.
        let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
        let _ = l.withhold("a", Why::Consumed);
        let _ = l.alias("b", "a");
        assert_eq!(l.withheld_reason(&"b"), Some(&Why::Consumed));

        // The first answer stands: a second withholding of the same backing
        // does not rewrite why it was already spoken for.
        let _ = l.withhold("b", Why::MovedOut);
        assert_eq!(l.withheld_reason(&"a"), Some(&Why::Consumed));
        assert_eq!(l.withheld_reason(&"ghost"), None);
    }

    #[test]
    fn test_withdraw_reopens_the_backing_where_withhold_closes_it() {
        let mut l = L::new();
        claim(&mut l, "a", Plan(1));
        assert!(l.withdraw(&"a"), "there was a filing to retract");
        assert!(l.is_empty());
        assert!(
            claim(&mut l, "a", Plan(2)).is_granted(),
            "a retraction leaves the backing claimable"
        );
        assert!(
            !l.withdraw(&"ghost"),
            "a name nobody declared filed nothing"
        );
    }

    /// The **shape** of the storage outlives every change of releaser.
    ///
    /// Who frees a buffer is a question with "nobody here" among its answers;
    /// what the buffer looks like is not, and the consumer performing the other
    /// release needs it. Keeping the two together is what forced a second table
    /// beside the ledger, written at the same site from the same value.
    #[test]
    fn test_the_plan_survives_a_withholding_and_a_retraction() {
        let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
        claim(&mut l, "a", Plan(7));
        let _ = l.withhold("a", Why::MovedOut);
        assert_eq!(
            l.plan(&"a"),
            Some(&Plan(7)),
            "the storage did not change because its releaser did"
        );
        assert!(!l.holds_release(&"a"), "and nothing here releases it");

        let mut m = L::new();
        m.claim("b", Plan(8));
        m.withdraw(&"b");
        assert_eq!(m.plan(&"b"), Some(&Plan(8)));
    }

    /// A plan reaches the ledger even when the claim is refused outright — the
    /// order a producer discovers the two facts in must not decide whether the
    /// shape is known.
    #[test]
    fn test_a_refused_claim_still_records_the_shape() {
        let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
        let _ = l.withhold("a", Why::Consumed);
        assert!(matches!(claim(&mut l, "a", Plan(3)), Claim::Withheld(_)));
        assert_eq!(
            l.plan(&"a"),
            Some(&Plan(3)),
            "withheld before the claim, and the shape is still the claim's"
        );
    }

    /// The shape follows its storage onto a merged backing, and the root's own
    /// answer stands — the same first-answer-wins the filing and the
    /// withholding follow.
    #[test]
    fn test_an_alias_carries_the_plan_onto_the_merged_backing() {
        let mut l = L::new();
        claim(&mut l, "src", Plan(1));
        let _ = l.alias("dst", "src");
        assert_eq!(l.plan(&"dst"), Some(&Plan(1)));

        let mut m = L::new();
        m.claim("root", Plan(1));
        m.claim("other", Plan(2));
        let _ = m.alias("other", "root");
        assert_eq!(m.plan(&"other"), Some(&Plan(1)), "the root's plan stands");
    }

    #[test]
    fn test_rebinding_a_place_hands_the_abandoned_storage_to_its_alias() {
        // `let old = self.f;` — the container releases the field, so `old`
        // owes nothing. Then `self.f = malloc(...)`: the container will
        // release the *new* buffer, and the old one is `old`'s to free.
        let mut l = L::new();
        claim(&mut l, "self.f", Plan(9));
        let _ = l.alias("old", "self.f");
        assert!(matches!(claim(&mut l, "old", Plan(1)), Claim::Held(_)));

        assert!(l.withdraw(&"self.f"), "the container's filing is retracted");
        l.rebind("self.f");
        assert!(
            claim(&mut l, "old", Plan(1)).is_granted(),
            "the abandoned buffer is the surviving alias's to release"
        );
        assert!(
            claim(&mut l, "self.f", Plan(2)).is_granted(),
            "the field's new storage is a backing of its own"
        );
        assert_eq!(l.len(), 2, "two buffers, two releases");
    }

    /// Two aliases of one container field, then the field is reassigned. Only
    /// the first alias may free the abandoned buffer — the second would
    /// double-free it, which is what a per-alias promotion list does.
    #[test]
    fn test_a_second_alias_of_an_abandoned_field_gets_no_release() {
        let mut l = L::new();
        claim(&mut l, "self.f", Plan(9));
        let _ = l.alias("a", "self.f");
        let _ = l.alias("b", "self.f");
        l.withdraw(&"self.f");
        l.rebind("self.f");
        assert!(claim(&mut l, "a", Plan(1)).is_granted());
        assert!(
            matches!(claim(&mut l, "b", Plan(2)), Claim::Held(_)),
            "one abandoned buffer gets one release, however many names reach it"
        );
    }

    #[test]
    fn test_claims_iterate_in_declaration_order() {
        let mut l = L::new();
        for (n, p) in [("a", 1u8), ("b", 2), ("c", 3)] {
            claim(&mut l, n, Plan(p));
        }
        let seen: Vec<_> = l.claims().map(|(k, p)| (*k, p.0)).collect();
        assert_eq!(seen, vec![("a", 1), ("b", 2), ("c", 3)]);
    }

    /// The guarantee, over every ordering of a small operation soup: whatever
    /// sequence of claims, aliases and withholdings a caller performs, no
    /// backing ever carries two releases, and no withheld backing carries one.
    ///
    /// Exhaustive rather than sampled — the failure this structure exists to
    /// prevent is a pair of producers meeting in an order nobody drew. The
    /// soup holds three independent groups on purpose: `a`/`b` collide (both
    /// claimed, then aliased), `c` is claimed and withheld, and `z` is
    /// untouched, so every ordering ends with two live releases over two
    /// backings and the uniqueness check has something to be about.
    #[test]
    fn prop_one_backing_never_carries_two_releases_under_any_operation_order() {
        #[derive(Clone, Copy, Debug)]
        enum Op {
            Claim(&'static str),
            Withhold(&'static str),
            Alias(&'static str, &'static str),
        }
        let ops = [
            Op::Claim("a"),
            Op::Claim("b"),
            Op::Alias("b", "a"),
            Op::Claim("c"),
            Op::Withhold("c"),
            Op::Claim("z"),
        ];
        let n = ops.len();
        let mut checked = 0usize;
        let mut orders_that_superseded = 0usize;
        // Every permutation of the six operations (720), by Lehmer code.
        for code in 0..720usize {
            let mut pool: Vec<Op> = ops.to_vec();
            let mut order = Vec::with_capacity(n);
            let mut rest = code;
            for slot in (1..=n).rev() {
                let pick = rest % slot;
                rest /= slot;
                order.push(pool.remove(pick));
            }
            let mut l = L::new();
            for k in ["a", "b", "c", "z"] {
                l.originate(k, Origin::Acquired);
            }
            let mut superseded_here = false;
            for (i, op) in order.iter().enumerate() {
                match *op {
                    Op::Claim(k) => {
                        l.claim(k, Plan(i as u8));
                    }
                    Op::Withhold(k) => {
                        superseded_here |= l.withhold(k, ()).superseded.is_some();
                    }
                    Op::Alias(k, of) => {
                        superseded_here |= l.alias(k, of).superseded.is_some();
                    }
                }
            }
            let mut per_backing: std::collections::BTreeSet<usize> = Default::default();
            for (name, _) in l.claims() {
                let b = l.backing_of(name).expect("a filed name is interned");
                assert!(
                    per_backing.insert(b.index()),
                    "two releases on backing {b:?} for order {order:?}"
                );
                assert!(
                    !l.is_withheld(name),
                    "a withheld backing kept a filing for order {order:?}"
                );
            }
            assert_eq!(
                l.len(),
                2,
                "the a/b collision leaves one release and `z` the other, for order {order:?}"
            );
            checked += 1;
            if superseded_here {
                orders_that_superseded += 1;
            }
        }
        assert_eq!(checked, 720, "every ordering was exercised");
        assert!(
            orders_that_superseded > 0,
            "no ordering ever displaced a filing, so the collapse was never tested"
        );
    }

    // ── the first link: origin ────────────────────────────────────────────

    #[test]
    fn test_a_claim_on_storage_nobody_vouched_for_is_unproven() {
        let mut l = L::new();
        l.declare("result");
        assert_eq!(l.claim("result", Plan(1)), Claim::Unproven(BackingId(0)));
        assert!(l.is_empty(), "an unproven claim files nothing");
        assert_eq!(
            l.plan(&"result"),
            Some(&Plan(1)),
            "the shape is still recorded"
        );
        assert_eq!(l.origin(&"result"), None);
    }

    #[test]
    fn test_a_stated_origin_lets_the_claim_through_whichever_came_first() {
        // Origin then claim.
        let mut l = L::new();
        l.originate("a", Origin::Acquired);
        assert!(l.claim("a", Plan(1)).is_granted());
        // Claim then origin then claim: the first refusal filed nothing, so
        // the backing is still open once its origin is known.
        let mut l = L::new();
        assert!(matches!(l.claim("b", Plan(1)), Claim::Unproven(_)));
        l.originate("b", Origin::Acquired);
        assert!(l.claim("b", Plan(2)).is_granted());
        assert_eq!(l.plan(&"b"), Some(&Plan(1)), "the first plan stands");
    }

    #[test]
    fn test_held_storage_may_be_claimed_to_say_who_releases_it() {
        // `let b = obj.f` — the field is Held; claiming it with a plan that
        // emits nothing is how a later alias is told it is second.
        let mut l = L::new();
        l.originate("obj.f", Origin::Held);
        assert!(l.claim("obj.f", Plan(0)).is_granted());
        let _ = l.alias("b", "obj.f");
        assert!(matches!(l.claim("b", Plan(9)), Claim::Held(_)));
        assert_eq!(l.origin(&"b"), Some(Origin::Held));
    }

    #[test]
    fn test_an_origin_follows_an_alias_onto_a_backing_that_had_none() {
        // `let b = a` where only `b`'s producer knew the storage was acquired.
        let mut l = L::new();
        l.declare("a");
        l.originate("b", Origin::Acquired);
        let _ = l.alias("b", "a");
        assert_eq!(l.origin(&"a"), Some(Origin::Acquired));
        assert!(l.claim("a", Plan(1)).is_granted());
    }

    #[test]
    fn test_the_first_origin_stands_across_an_alias() {
        let mut l = L::new();
        l.originate("a", Origin::Held);
        l.originate("b", Origin::Acquired);
        let _ = l.alias("b", "a");
        assert_eq!(
            l.origin(&"b"),
            Some(Origin::Held),
            "the canonical owner's answer"
        );
    }

    #[test]
    fn test_a_rebound_place_starts_with_no_origin() {
        let mut l = L::new();
        l.originate("self.f", Origin::Held);
        l.rebind("self.f");
        assert_eq!(l.origin(&"self.f"), None, "the store says what it placed");
        assert!(matches!(l.claim("self.f", Plan(1)), Claim::Unproven(_)));
    }

    // ── the reassignment: repoint ─────────────────────────────────────────

    /// `let a = malloc(); let b = a; let c = malloc(); a = c;` — the release
    /// `a` held passes to `b`, which still reaches the first buffer.
    #[test]
    fn test_repoint_hands_the_release_to_the_name_left_behind() {
        let mut l = L::new();
        assert!(claim(&mut l, "a", Plan(1)).is_granted());
        let _ = l.alias("b", "a");
        assert!(claim(&mut l, "c", Plan(2)).is_granted());
        let r = l.repoint("a", "c");
        assert_eq!(r.successor, Some("b"));
        assert_eq!(r.abandoned, None);
        assert_eq!(l.holder(&"b"), Some(&"b"), "`b` releases the old buffer");
        assert_eq!(l.holder(&"a"), Some(&"c"), "`c` still releases the new one");
        assert_eq!(l.len(), 2, "two buffers, two releases");
        assert!(matches!(l.claim("a", Plan(3)), Claim::Held(_)));
    }

    #[test]
    fn test_repoint_of_the_last_name_withdraws_and_reports_abandonment() {
        let mut l = L::new();
        assert!(claim(&mut l, "a", Plan(1)).is_granted());
        assert!(claim(&mut l, "c", Plan(2)).is_granted());
        let r = l.repoint("a", "c");
        assert_eq!(r.successor, None);
        assert_eq!(r.abandoned, Some(BackingId(0)));
        assert_eq!(l.len(), 1, "the old buffer's release was withdrawn");
        assert!(
            l.unaccounted().any(|b| b == BackingId(0)),
            "the abandoned buffer is what nobody decided about"
        );
        assert_eq!(l.plan(&"a"), Some(&Plan(2)), "`a` reads the joined backing");
    }

    #[test]
    fn test_repoint_leaves_the_joined_backing_untouched() {
        let mut l = L::new();
        claim(&mut l, "a", Plan(1));
        l.originate("c", Origin::Acquired);
        let _ = l.withhold("c", ());
        let r = l.repoint("a", "c");
        assert_eq!(r.successor, None);
        assert!(l.is_withheld(&"a"), "`a` now reaches withheld storage");
        assert!(matches!(l.claim("a", Plan(3)), Claim::Withheld(_)));
    }

    #[test]
    fn test_repoint_by_a_name_that_did_not_hold_the_release_moves_nothing() {
        let mut l = L::new();
        claim(&mut l, "a", Plan(1));
        let _ = l.alias("b", "a");
        claim(&mut l, "c", Plan(2));
        let r = l.repoint("b", "c");
        assert_eq!(r.successor, None, "`a` held it and still does");
        assert_eq!(l.holder(&"a"), Some(&"a"));
    }

    /// Every ordering of a declaration, an alias, a reassignment and a hand
    /// free: one release per backing, and the release of the buffer the
    /// reassigned name left is held by exactly one of the names still
    /// reaching it.
    #[test]
    fn prop_a_reassignment_never_leaves_a_backing_with_two_releases() {
        #[derive(Clone, Copy, Debug)]
        enum Op {
            Claim(&'static str),
            Alias(&'static str, &'static str),
            Repoint(&'static str, &'static str),
            Withhold(&'static str),
        }
        let ops = [
            Op::Claim("a"),
            Op::Alias("b", "a"),
            Op::Claim("c"),
            Op::Repoint("a", "c"),
            Op::Withhold("c"),
            Op::Claim("z"),
        ];
        let n = ops.len();
        let mut orders_with_a_successor = 0usize;
        for code in 0..720usize {
            let mut pool: Vec<Op> = ops.to_vec();
            let mut order = Vec::with_capacity(n);
            let mut rest = code;
            for slot in (1..=n).rev() {
                let pick = rest % slot;
                rest /= slot;
                order.push(pool.remove(pick));
            }
            let mut l = L::new();
            for k in ["a", "b", "c", "z"] {
                l.originate(k, Origin::Acquired);
            }
            for (i, op) in order.iter().enumerate() {
                match *op {
                    Op::Claim(k) => {
                        l.claim(k, Plan(i as u8));
                    }
                    Op::Alias(k, of) => {
                        let _ = l.alias(k, of);
                    }
                    Op::Repoint(k, of) => {
                        orders_with_a_successor +=
                            usize::from(l.repoint(k, of).successor.is_some());
                    }
                    Op::Withhold(k) => {
                        let _ = l.withhold(k, ());
                    }
                }
            }
            let mut per_backing: std::collections::BTreeSet<usize> = Default::default();
            for (name, _) in l.claims() {
                let b = l.backing_of(name).expect("a filed name is interned");
                assert!(
                    per_backing.insert(b.index()),
                    "two releases on backing {b:?} for order {order:?}"
                );
                assert!(
                    l.backings.members(b).contains(name),
                    "a release held by a name that no longer reaches it, for order {order:?}"
                );
                assert!(
                    !l.is_withheld(name),
                    "a withheld backing kept a filing for order {order:?}"
                );
            }
        }
        assert!(
            orders_with_a_successor > 0,
            "no ordering ever handed a release on, so the pass-over was never tested"
        );
    }

    /// The origin may arrive at any point, or never: a filed release always has
    /// one behind it, and some ordering must have refused a claim for want of
    /// it, or the gate was never exercised.
    #[test]
    fn prop_a_filed_release_always_has_an_origin_behind_it() {
        #[derive(Clone, Copy, Debug)]
        enum Op {
            Originate(&'static str),
            Claim(&'static str),
            Alias(&'static str, &'static str),
            Withhold(&'static str),
        }
        let ops = [
            Op::Originate("a"),
            Op::Claim("a"),
            Op::Alias("b", "a"),
            Op::Claim("b"),
            Op::Withhold("c"),
            Op::Claim("c"),
        ];
        let n = ops.len();
        let mut refused_unproven = 0usize;
        for code in 0..720usize {
            let mut pool: Vec<Op> = ops.to_vec();
            let mut order = Vec::with_capacity(n);
            let mut rest = code;
            for slot in (1..=n).rev() {
                let pick = rest % slot;
                rest /= slot;
                order.push(pool.remove(pick));
            }
            let mut l = L::new();
            for (i, op) in order.iter().enumerate() {
                match *op {
                    Op::Originate(k) => {
                        l.originate(k, Origin::Acquired);
                    }
                    Op::Claim(k) => {
                        refused_unproven +=
                            usize::from(matches!(l.claim(k, Plan(i as u8)), Claim::Unproven(_)));
                    }
                    Op::Alias(k, of) => {
                        let _ = l.alias(k, of);
                    }
                    Op::Withhold(k) => {
                        let _ = l.withhold(k, ());
                    }
                }
            }
            for (name, _) in l.claims() {
                assert!(
                    l.origin(name).is_some(),
                    "a release with no origin behind it, for order {order:?}"
                );
            }
        }
        assert!(refused_unproven > 0, "no ordering ever met the gate");
    }
}
