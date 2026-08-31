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
//! # The three answers, and why they are three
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
}

impl Claim {
    /// The backing the request was about, whatever the verdict.
    pub fn backing(self) -> BackingId {
        match self {
            Claim::Granted(b) | Claim::Held(b) | Claim::Withheld(b) => b,
        }
    }

    /// The backing when the claim was filed, `None` otherwise — the shape a
    /// caller that only proceeds on success wants.
    pub fn granted(self) -> Option<BackingId> {
        match self {
            Claim::Granted(b) => Some(b),
            Claim::Held(_) | Claim::Withheld(_) => None,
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
}

impl<K, P, R> Default for ReleaseLedger<K, P, R> {
    fn default() -> Self {
        ReleaseLedger {
            backings: Backings::default(),
            plans: BTreeMap::new(),
            filed: BTreeMap::new(),
            withheld: BTreeMap::new(),
        }
    }
}

impl<K: Eq + Hash + Clone, P, R> ReleaseLedger<K, P, R> {
    /// An empty ledger: no name, no backing, no filing.
    pub fn new() -> Self {
        Self::default()
    }

    /// `name` denotes a backing of its own — the declaration of a fresh
    /// allocation. Idempotent: a name already known keeps the backing it
    /// reaches, merged or not.
    pub fn declare(&mut self, name: K) -> BackingId {
        self.backings.intern(name)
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
    pub fn claim(&mut self, name: K, plan: P) -> Claim {
        let backing = self.backings.intern(name.clone());
        let idx = backing.index();
        self.plans.entry(idx).or_insert(plan);
        if self.withheld.contains_key(&idx) {
            return Claim::Withheld(backing);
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

    #[test]
    fn test_a_second_claim_on_one_backing_is_refused_not_filed() {
        let mut l = L::new();
        assert_eq!(l.claim("a", Plan(1)), Claim::Granted(BackingId(0)));
        assert_eq!(l.claim("a", Plan(2)), Claim::Held(BackingId(0)));
        assert_eq!(l.len(), 1, "the refused claim must not be filed");
        assert_eq!(l.plan(&"a"), Some(&Plan(1)), "the first plan stands");
    }

    #[test]
    fn test_an_alias_of_a_claimed_backing_is_told_it_is_second() {
        // `let b = a` — one buffer, two names. The producer that files against
        // `b` need not have recognised the alias.
        let mut l = L::new();
        l.claim("a", Plan(1));
        let _ = l.alias("b", "a");
        assert!(matches!(l.claim("b", Plan(2)), Claim::Held(_)));
        assert_eq!(l.len(), 1);
        assert!(l.holds_release(&"a"));
        assert!(!l.holds_release(&"b"), "the alias releases nothing");
    }

    #[test]
    fn test_aliasing_after_both_claimed_keeps_the_canonical_owner() {
        // The two producers each filed before the alias was known — the case a
        // skip set discovers too late. The merge drops one, and says which.
        let mut l = L::new();
        l.claim("a", Plan(1));
        l.claim("c", Plan(2));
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
        l.claim("a", Plan(1));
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
        after.claim("a", Plan(1));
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
        assert!(matches!(l.claim("b", Plan(1)), Claim::Withheld(_)));

        let mut other = L::new();
        other.claim("c", Plan(1));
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
        l.claim("a", Plan(1));
        assert!(l.withdraw(&"a"), "there was a filing to retract");
        assert!(l.is_empty());
        assert!(
            l.claim("a", Plan(2)).is_granted(),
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
        l.claim("a", Plan(7));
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
        assert!(matches!(l.claim("a", Plan(3)), Claim::Withheld(_)));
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
        l.claim("src", Plan(1));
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
        l.claim("self.f", Plan(9));
        let _ = l.alias("old", "self.f");
        assert!(matches!(l.claim("old", Plan(1)), Claim::Held(_)));

        assert!(l.withdraw(&"self.f"), "the container's filing is retracted");
        l.rebind("self.f");
        assert!(
            l.claim("old", Plan(1)).is_granted(),
            "the abandoned buffer is the surviving alias's to release"
        );
        assert!(
            l.claim("self.f", Plan(2)).is_granted(),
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
        l.claim("self.f", Plan(9));
        let _ = l.alias("a", "self.f");
        let _ = l.alias("b", "self.f");
        l.withdraw(&"self.f");
        l.rebind("self.f");
        assert!(l.claim("a", Plan(1)).is_granted());
        assert!(
            matches!(l.claim("b", Plan(2)), Claim::Held(_)),
            "one abandoned buffer gets one release, however many names reach it"
        );
    }

    #[test]
    fn test_claims_iterate_in_declaration_order() {
        let mut l = L::new();
        for (n, p) in [("a", 1u8), ("b", 2), ("c", 3)] {
            l.claim(n, Plan(p));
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
}
