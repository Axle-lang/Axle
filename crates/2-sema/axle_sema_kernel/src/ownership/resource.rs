//! What is known about a backing's release, and the handle that transitions it.
//!
//! Split from [`super::ledger`] because it answers the other question. That
//! module is the registry's **write** side — declare, alias, claim, withhold,
//! rebind. This one is the **read** side plus the shape a producer holds:
//! [`ResourceState`] says what is true of one backing, [`Resource`] lets a
//! producer address it and transition it rather than pass its name to each
//! call, and [`ReleaseLedger::unaccounted`] enumerates the state that had no
//! name — storage nobody decided about.

use std::hash::Hash;

use super::backing::BackingId;
use super::ledger::{Claim, Displaced, Origin, ReleaseLedger, Repointed};

/// What is known about one backing's release — the resource's state, as a
/// value rather than as the outcome of two lookups.
///
/// The three arms are the whole space, and the third is why this type exists:
/// "filed" and "withheld" each had a map, and *neither* had a name. A backing
/// in neither map is storage no producer ever decided about, which reads at
/// every call site exactly like storage somebody decided to leave alone —
/// and is the state a leak lives in.
#[derive(Debug, PartialEq, Eq)]
pub enum ResourceState<'a, K, P, R> {
    /// A release is filed: `by` owes it, `plan` is its shape.
    Claimed {
        by: &'a K,
        plan: Option<&'a P>,
        origin: Origin,
    },
    /// Released outside the ledger, for the caller's `reason`.
    Withheld {
        reason: &'a R,
        plan: Option<&'a P>,
        origin: Option<Origin>,
    },
    /// Nobody has decided. Not a synonym for "deliberately leaked": a
    /// producer that means to leave storage alone says so with
    /// [`ReleaseLedger::withhold`], which moves it out of this arm.
    ///
    /// Two readings, told apart by `origin`. Storage this body acquired and
    /// nobody decided about is a release nobody filed — a leak by omission.
    /// Storage with no origin is a release the gate refused for want of a
    /// fact — the other direction, and the one that is safe.
    Unaccounted {
        plan: Option<&'a P>,
        origin: Option<Origin>,
    },
}

impl<K, P, R> ResourceState<'_, K, P, R> {
    /// `true` for the arm no producer has answered — the floor a consumer
    /// checks when it wants "did anyone look at this storage".
    pub fn is_unaccounted(&self) -> bool {
        matches!(self, ResourceState::Unaccounted { .. })
    }

    /// The storage's shape, whichever arm holds it.
    pub fn plan(&self) -> Option<&P> {
        match self {
            ResourceState::Claimed { plan, .. }
            | ResourceState::Withheld { plan, .. }
            | ResourceState::Unaccounted { plan, .. } => *plan,
        }
    }

    /// How this body obtained the storage, whichever arm holds it — `None`
    /// when nobody said.
    pub fn origin(&self) -> Option<Origin> {
        match self {
            ResourceState::Claimed { origin, .. } => Some(*origin),
            ResourceState::Withheld { origin, .. } | ResourceState::Unaccounted { origin, .. } => {
                *origin
            }
        }
    }
}

/// One resource, addressed by a name, with its release as a **transition on
/// it** rather than a call about it.
///
/// `ledger.resource(name).claim(plan)` and `ledger.claim(name, plan)` do the
/// same thing; the first says what is true — the storage is the subject, and
/// filing a release is something that happens *to* it. A producer holding one
/// of these cannot address two resources at once, which is the shape a
/// transition wants.
pub struct Resource<'a, K, P, R> {
    ledger: &'a mut ReleaseLedger<K, P, R>,
    name: K,
}

impl<K: Eq + Hash + Clone, P, R> Resource<'_, K, P, R> {
    /// File this resource's one release. See [`ReleaseLedger::claim`].
    pub fn claim(self, plan: P) -> Claim {
        self.ledger.claim(self.name, plan)
    }

    /// Record that this resource is released elsewhere. See
    /// [`ReleaseLedger::withhold`].
    pub fn withhold(self, reason: R) -> Displaced<K>
    where
        R: Clone,
    {
        self.ledger.withhold(self.name, reason)
    }

    /// Make this name reach `of`'s storage. See [`ReleaseLedger::alias`].
    pub fn alias_of(self, of: K) -> Displaced<K> {
        self.ledger.alias(self.name, of)
    }

    /// State how this body obtained the storage. See
    /// [`ReleaseLedger::originate`].
    pub fn originate(self, origin: Origin) -> BackingId {
        self.ledger.originate(self.name, origin)
    }

    /// Reassign this name to `of`'s storage, leaving its aliases where they
    /// were. See [`ReleaseLedger::repoint`].
    pub fn repoint_to(self, of: K) -> Repointed<K> {
        self.ledger.repoint(self.name, of)
    }

    /// Point this name at fresh storage, abandoning what it reached. See
    /// [`ReleaseLedger::rebind`].
    pub fn rebind(self) -> BackingId {
        self.ledger.rebind(self.name)
    }

    /// This resource's state, interning the name if it is new — so an
    /// unknown name reads `Unaccounted` rather than absent.
    pub fn state(&mut self) -> ResourceState<'_, K, P, R> {
        let backing = self.ledger.backings.intern(self.name.clone());
        self.ledger.state_of(backing)
    }
}

impl<K: Eq + Hash + Clone, P, R> ReleaseLedger<K, P, R> {
    /// This resource, as a handle whose operations are transitions on it.
    ///
    /// The name is interned on use, so a resource is addressable before any
    /// producer has decided anything about it — which is what makes
    /// [`ResourceState::Unaccounted`] reachable rather than hypothetical.
    pub fn resource(&mut self, name: K) -> Resource<'_, K, P, R> {
        Resource { ledger: self, name }
    }

    /// The state of the backing `name` reaches, or `None` when the name was
    /// never seen.
    pub fn state(&self, name: &K) -> Option<ResourceState<'_, K, P, R>> {
        self.backings.find(name).map(|b| self.state_of(b))
    }

    /// The state of one backing, by id.
    pub fn state_of(&self, backing: BackingId) -> ResourceState<'_, K, P, R> {
        let idx = self.backings.resolve(backing).index();
        let plan = self.plans.get(&idx);
        let origin = self.origins.get(&idx).copied();
        if let Some(reason) = self.withheld.get(&idx) {
            return ResourceState::Withheld {
                reason,
                plan,
                origin,
            };
        }
        match (self.filed.get(&idx), origin) {
            // A filing exists only on a backing with an origin: `claim` refuses
            // before it files. Reading the origin back as the arm's own field
            // is that invariant, stated where it is consumed.
            (Some(by), Some(origin)) => ResourceState::Claimed { by, plan, origin },
            (None, _) => ResourceState::Unaccounted { plan, origin },
            // Unreachable through the ledger's own writers; read as "nobody
            // decided", the answer that cannot hide a leak.
            (Some(_), None) => ResourceState::Unaccounted { plan, origin },
        }
    }

    /// Hand every backing nobody decided about to `reason`, and answer how
    /// many there were.
    ///
    /// The closing move of a walk that files as it goes: what is still open at
    /// the end is what no producer here claimed, and a consumer usually knows
    /// one fact about all of it at once — that some *other* producer owns it.
    /// Saying so leaves [`Self::unaccounted`] meaning one thing only: a
    /// backing nobody decided about **and** nobody handed over, which is a
    /// missing clause rather than a division of labour.
    ///
    /// Only the kernel can offer this. [`Self::withhold`] closes a backing by
    /// **name**, and a ledger does not hand out the names reaching a backing —
    /// so a consumer doing this itself keeps a parallel set of every name it
    /// touched, which is a second table written at one site: the drift this
    /// structure exists to remove.
    ///
    /// A backing already claimed or withheld is untouched, so an existing
    /// filing is never revoked.
    pub fn withhold_unaccounted(&mut self, reason: R) -> usize
    where
        R: Clone,
    {
        let open: Vec<usize> = self.unaccounted().map(|b| b.index()).collect();
        for idx in &open {
            self.withheld.insert(*idx, reason.clone());
        }
        open.len()
    }

    /// Every backing no producer has decided about — neither filed nor
    /// withheld.
    ///
    /// The **floor**, and the half the exactly-once discipline does not
    /// cover on its own: [`Self::claim`] refusing a second release bounds a
    /// backing at *at most* one, and says nothing about a backing that got
    /// none. A leak is that second failure, and it is invisible to every
    /// per-producer check because no producer ran.
    ///
    /// Abandoned storage is here too, which is the shape a store to a place
    /// creates: [`Self::rebind`] leaves the old backing behind, still filed
    /// the way it was — or, when nothing had filed it, in this iterator.
    ///
    /// Canonical backings only: an aliased one resolves to its root, and the
    /// root is what carries the answer.
    pub fn unaccounted(&self) -> impl Iterator<Item = BackingId> + '_ {
        (0..self.backings.len())
            .map(BackingId)
            .filter(|id| self.backings.resolve(*id) == *id)
            .filter(|id| {
                let idx = id.index();
                !self.filed.contains_key(&idx) && !self.withheld.contains_key(&idx)
            })
    }

    /// The unaccounted backings this body **acquired** — a release nobody
    /// filed on storage somebody vouched for. The leak-by-omission reading of
    /// the floor, and the one a consumer should find empty.
    pub fn unaccounted_acquired(&self) -> impl Iterator<Item = BackingId> + '_ {
        self.unaccounted()
            .filter(|id| self.origins.get(&id.index()) == Some(&Origin::Acquired))
    }

    /// The unaccounted backings with no stated origin — any claim on them
    /// comes back [`Claim::Unproven`]. Not a defect of the ledger's: the fact
    /// that would let them through is one no producer supplied, which is
    /// what a consumer reporting "why is this not released" reads.
    pub fn unproven(&self) -> impl Iterator<Item = BackingId> + '_ {
        self.unaccounted()
            .filter(|id| !self.origins.contains_key(&id.index()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// A claim on storage this body acquired, so the tests read as claims.
    fn claim<P>(
        l: &mut ReleaseLedger<&'static str, P, &'static str>,
        k: &'static str,
        p: P,
    ) -> Claim {
        l.originate(k, Origin::Acquired);
        ReleaseLedger::claim(l, k, p)
    }

    // ── the resource's state, and the arm that had no name ───────────────

    /// The three states are the whole space, and a name nobody decided about
    /// lands in the third rather than resolving to nothing.
    #[test]
    fn test_state_names_all_three_answers() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.declare("open");
        let _ = claim(&mut l, "filed", 1);
        // `Displaced` is `#[must_use]`: dropping it is how a revoked releaser
        // once survived on an emission stack. Nothing was filed here, so it
        // supersedes nothing — asserted rather than discarded.
        assert_eq!(l.withhold("elsewhere", "freed by hand").superseded, None);

        assert!(l.state(&"open").expect("declared").is_unaccounted());
        assert!(matches!(
            l.state(&"filed"),
            Some(ResourceState::Claimed { .. })
        ));
        assert!(matches!(
            l.state(&"elsewhere"),
            Some(ResourceState::Withheld { .. })
        ));
        assert_eq!(l.state(&"never-seen"), None);
    }

    /// A withholding is a *decision*, so it leaves the unaccounted set — that
    /// is the whole difference between "deliberately leaked" and "nobody
    /// looked", which the two-map model could not express.
    #[test]
    fn test_unaccounted_holds_only_what_nobody_decided() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        let open = l.declare("open");
        let _ = claim(&mut l, "filed", 1);
        assert_eq!(
            l.withhold("elsewhere", "moved into a callee").superseded,
            None
        );

        let out: Vec<_> = l.unaccounted().collect();
        assert_eq!(out, vec![open], "only the one no producer answered for");
    }

    /// The shape a store to a place makes, and the one a constructor's second
    /// store makes: `rebind` leaves the old storage behind under no name. With
    /// nothing filed against it, it is exactly what `unaccounted` is for — the
    /// leak, as a value, before any program has run.
    #[test]
    fn test_rebind_leaves_the_abandoned_backing_unaccounted() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        let first = l.declare("self.buf");
        let second = l.rebind("self.buf");
        assert_ne!(first, second, "the name reaches fresh storage");

        let out: Vec<_> = l.unaccounted().collect();
        assert!(
            out.contains(&first),
            "the displaced allocation is storage nobody released"
        );
        assert!(out.contains(&second), "and so is the one that replaced it");
    }

    /// The half that keeps the guard above honest: claim the abandoned
    /// backing through a surviving alias — the migration `rebind`'s own doc
    /// prescribes — and it leaves the set. A collapse that reported every
    /// backing forever would pass the test above and mean nothing.
    #[test]
    fn test_a_claimed_abandoned_backing_leaves_the_unaccounted_set() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.declare("self.buf");
        assert_eq!(l.alias("old", "self.buf").superseded, None);
        let _ = claim(&mut l, "old", 7);
        let second = l.rebind("self.buf");
        let _ = claim(&mut l, "self.buf", 9);

        let out: Vec<_> = l.unaccounted().collect();
        assert!(out.is_empty(), "both allocations have a releaser: {out:?}");
        assert!(matches!(l.state_of(second), ResourceState::Claimed { .. }));
    }

    /// The handle spells the same transitions, so a producer can hold the
    /// resource rather than pass its name to each call.
    #[test]
    fn test_resource_handle_files_the_same_release() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.resource("a").originate(Origin::Acquired);
        assert!(l.resource("a").claim(3).is_granted());
        assert!(matches!(
            l.resource("a").state(),
            ResourceState::Claimed { .. }
        ));
        // A name the ledger has never seen is addressable, and reads as the
        // arm that says so.
        assert!(l.resource("b").state().is_unaccounted());
    }

    /// The closing move: what a walk leaves open is handed over in one call,
    /// so `unaccounted` goes back to meaning "a clause is missing".
    #[test]
    fn test_withhold_unaccounted_closes_only_what_nobody_decided() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.declare("open.a");
        l.declare("open.b");
        let _ = claim(&mut l, "filed", 1);
        assert_eq!(l.withhold_unaccounted("owned elsewhere"), 2);
        assert_eq!(l.unaccounted().count(), 0);
        assert!(matches!(
            l.state(&"open.a"),
            Some(ResourceState::Withheld { .. })
        ));
    }

    /// The half that matters for a memory pass: a filing already made is not
    /// revoked. `withhold` by name drops one; this must not, or the closing
    /// move would silently un-file every release the walk had granted.
    #[test]
    fn test_withhold_unaccounted_leaves_a_filed_release_alone() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        let _ = claim(&mut l, "filed", 1);
        l.withhold_unaccounted("owned elsewhere");
        assert!(matches!(
            l.state(&"filed"),
            Some(ResourceState::Claimed { by: &"filed", .. })
        ));
    }

    // ── the floor, read two ways ──────────────────────────────────────────

    #[test]
    fn test_the_floor_tells_a_leak_from_a_refusal() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.originate("acquired_and_forgotten", Origin::Acquired);
        l.declare("call_result");
        assert!(matches!(l.claim("call_result", 1), Claim::Unproven(_)));
        let leaks: Vec<_> = l.unaccounted_acquired().collect();
        let refused: Vec<_> = l.unproven().collect();
        assert_eq!(leaks, vec![BackingId(0)], "acquired here, nobody decided");
        assert_eq!(
            refused,
            vec![BackingId(1)],
            "nobody vouched, so nothing was granted"
        );
        assert_eq!(l.unaccounted().count(), 2, "both are on the floor");
    }

    #[test]
    fn test_state_reports_the_origin_behind_every_arm() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        let _ = claim(&mut l, "filed", 1);
        l.originate("held", Origin::Held);
        assert_eq!(l.withhold("held", "container").superseded, None);
        l.declare("open");
        assert_eq!(
            l.state(&"filed").expect("known").origin(),
            Some(Origin::Acquired)
        );
        assert_eq!(
            l.state(&"held").expect("known").origin(),
            Some(Origin::Held)
        );
        assert_eq!(l.state(&"open").expect("known").origin(), None);
    }

    #[test]
    fn test_resource_handle_originates_and_repoints() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.resource("a").originate(Origin::Acquired);
        assert!(l.resource("a").claim(1).is_granted());
        let _ = l.resource("b").alias_of("a");
        l.resource("c").originate(Origin::Acquired);
        let moved = l.resource("a").repoint_to("c");
        assert_eq!(moved.successor, Some("b"));
        assert!(l.holds_release(&"b"));
    }

    // ── the closing move, and the floor it leaves ────────────────────────

    #[test]
    fn test_withhold_unaccounted_on_an_empty_ledger_closes_nothing() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        assert_eq!(l.withhold_unaccounted("owned elsewhere"), 0);
        assert!(l.is_empty());
        assert_eq!(l.unaccounted().count(), 0);
    }

    #[test]
    fn test_withhold_unaccounted_closes_an_unproven_backing_so_a_later_claim_is_withheld() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.declare("result");
        assert_eq!(l.withhold_unaccounted("owned elsewhere"), 1);
        assert!(
            matches!(l.claim("result", 1), Claim::Withheld(_)),
            "the withholding answers before the origin gate"
        );
    }

    #[test]
    fn test_an_unproven_claim_then_the_closing_move_reads_as_withheld_with_its_shape() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        assert!(matches!(l.claim("result", 1), Claim::Unproven(_)));
        assert_eq!(l.withhold_unaccounted("owned elsewhere"), 1);
        assert!(matches!(
            l.state(&"result"),
            Some(ResourceState::Withheld {
                reason: &"owned elsewhere",
                plan: Some(&1),
                origin: None,
            })
        ));
    }

    #[test]
    fn test_a_second_closing_move_counts_nothing_and_keeps_the_first_reason() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.declare("open");
        assert_eq!(l.withhold_unaccounted("first"), 1);
        assert_eq!(l.withhold_unaccounted("second"), 0);
        assert_eq!(l.withheld_reason(&"open"), Some(&"first"));
    }

    #[test]
    fn test_the_closing_move_takes_an_acquired_leak_off_the_acquired_floor() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.originate("forgotten", Origin::Acquired);
        assert_eq!(l.unaccounted_acquired().count(), 1);
        assert_eq!(l.withhold_unaccounted("owned elsewhere"), 1);
        assert_eq!(l.unaccounted_acquired().count(), 0);
    }

    #[test]
    fn test_unaccounted_lists_an_aliased_storage_once() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.declare("a");
        let _ = l.alias("b", "a");
        let _ = l.alias("c", "a");
        assert_eq!(l.unaccounted().count(), 1);
    }

    #[test]
    fn test_the_floors_split_by_origin_and_leave_a_held_backing_to_its_container() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.originate("acquired", Origin::Acquired);
        l.originate("held", Origin::Held);
        l.declare("unknown");
        let acquired: Vec<_> = l.unaccounted_acquired().collect();
        let unproven: Vec<_> = l.unproven().collect();
        assert_eq!(acquired, vec![BackingId(0)]);
        assert_eq!(
            unproven,
            vec![BackingId(2)],
            "a Held backing is the container's to release"
        );
        assert_eq!(l.unaccounted().count(), 3);
    }

    #[test]
    fn test_withholding_one_name_of_an_acquired_pair_takes_both_names_off_the_floor() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.originate("a", Origin::Acquired);
        let _ = l.alias("b", "a");
        let _ = l.withhold("b", "freed by hand");
        assert_eq!(l.unaccounted().count(), 0);
        assert_eq!(l.unaccounted_acquired().count(), 0);
    }

    // ── the handle and the state, read through aliases and merges ────────

    #[test]
    fn test_state_of_an_id_taken_before_a_merge_reads_the_surviving_backing() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        let stale = l.originate("a", Origin::Acquired);
        l.originate("b", Origin::Acquired);
        assert!(l.resource("b").claim(1).is_granted());
        let _ = l.alias("a", "b");
        assert!(matches!(
            l.state_of(stale),
            ResourceState::Claimed { by: &"b", .. }
        ));
    }

    #[test]
    fn test_resource_alias_of_makes_the_named_target_the_canonical_owner() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        let target = l.resource("a").originate(Origin::Acquired);
        let _ = l.resource("b").alias_of("a");
        assert_eq!(l.backing_of(&"b"), Some(target));
    }

    #[test]
    fn test_resource_withhold_closes_the_backing_and_reports_the_filing_it_displaced() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.resource("a").originate(Origin::Acquired);
        assert!(l.resource("a").claim(1).is_granted());
        let displaced = l.resource("a").withhold("freed by hand");
        assert_eq!(displaced.superseded, Some("a"));
        assert!(matches!(
            l.state(&"a"),
            Some(ResourceState::Withheld {
                reason: &"freed by hand",
                ..
            })
        ));
    }

    #[test]
    fn test_resource_rebind_returns_the_fresh_backing_the_name_now_reaches() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        let old = l.resource("self.f").originate(Origin::Acquired);
        let fresh = l.resource("self.f").rebind();
        assert_ne!(fresh, old);
        assert_eq!(l.backing_of(&"self.f"), Some(fresh));
    }

    #[test]
    fn test_a_claimed_state_names_the_releaser_even_when_read_through_an_alias() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.originate("a", Origin::Acquired);
        assert!(l.claim("a", 1).is_granted());
        let _ = l.alias("b", "a");
        assert!(matches!(
            l.state(&"b"),
            Some(ResourceState::Claimed { by: &"a", .. })
        ));
    }

    #[test]
    fn test_an_unproven_claim_reads_as_unaccounted_with_its_shape_and_no_origin() {
        let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
        l.declare("call_result");
        assert!(matches!(l.claim("call_result", 4), Claim::Unproven(_)));
        let state = l.state(&"call_result").expect("declared");
        assert!(state.is_unaccounted());
        assert_eq!(
            state.plan(),
            Some(&4),
            "the refused claim still recorded the shape"
        );
        assert_eq!(state.origin(), None);
    }

    /// Every ordering of declarations, origins, aliases, withholdings and
    /// claims: the storage the state reads report as unaccounted is exactly
    /// the storage the floor lists, each counted once however many names reach
    /// it.
    #[test]
    fn prop_the_floor_counts_each_unaccounted_storage_once_under_every_operation_order() {
        #[derive(Clone, Copy, Debug)]
        enum Op {
            Originate(&'static str),
            Claim(&'static str),
            Withhold(&'static str),
            Alias(&'static str, &'static str),
            Declare(&'static str),
        }
        let ops = [
            Op::Originate("a"),
            Op::Claim("a"),
            Op::Withhold("b"),
            Op::Alias("b", "a"),
            Op::Declare("c"),
            Op::Claim("c"),
        ];
        let n = ops.len();
        let mut orders_with_a_floor = 0usize;
        for code in 0..(1..=n).product::<usize>() {
            let mut pool: Vec<Op> = ops.to_vec();
            let mut order = Vec::with_capacity(n);
            let mut rest = code;
            for slot in (1..=n).rev() {
                let pick = rest % slot;
                rest /= slot;
                order.push(pool.remove(pick));
            }
            let mut l: ReleaseLedger<&str, u8, &str> = ReleaseLedger::new();
            for (i, op) in order.iter().enumerate() {
                match *op {
                    Op::Originate(k) => {
                        l.originate(k, Origin::Acquired);
                    }
                    Op::Claim(k) => {
                        let _ = l.claim(k, i as u8);
                    }
                    Op::Withhold(k) => {
                        let _ = l.withhold(k, "elsewhere");
                    }
                    Op::Alias(k, of) => {
                        let _ = l.alias(k, of);
                    }
                    Op::Declare(k) => {
                        l.declare(k);
                    }
                }
            }
            let mut unaccounted_roots = BTreeSet::new();
            for name in ["a", "b", "c"] {
                if l.state(&name).is_some_and(|state| state.is_unaccounted()) {
                    let root = l
                        .backing_of(&name)
                        .expect("an unaccounted name is interned");
                    unaccounted_roots.insert(root.index());
                }
            }
            assert_eq!(
                unaccounted_roots.len(),
                l.unaccounted().count(),
                "the state reads and the floor disagree, for order {order:?}"
            );
            if l.unaccounted().count() > 0 {
                orders_with_a_floor += 1;
            }
        }
        assert!(
            orders_with_a_floor > 0,
            "no ordering ever left storage on the floor"
        );
    }
}
