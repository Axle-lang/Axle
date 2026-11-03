//! The operations that change what the ledger says.
//!
//! Each one states a fact about a *name* — this body obtained its storage,
//! this name reaches that one's, this storage is released elsewhere — and
//! answers with what that did to the filings already in place. None of them
//! decides anything about emission: which block a release is owed at, and
//! which of two producers stands down, are the consumer's, and the report is
//! what the consumer reads to settle them.

use std::hash::Hash;

use super::super::backing::BackingId;
use super::{Claim, Displaced, Origin, ReleaseLedger, Repointed};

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
            // The slot duty rides the backing, so it must merge with the rest
            // of it. An incompatibility is recorded rather than resolved.
            self.merge_elements(root, idx);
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
    pub fn withhold(&mut self, name: K, reason: R) -> Displaced<K>
    where
        R: Clone,
    {
        let backing = self.backings.intern(name.clone());
        let idx = backing.index();
        let superseded = self.filed.remove(&idx);
        self.withheld.entry(idx).or_insert(reason.clone());
        // Recorded against the name as well as the storage — see
        // `withheld_by_name` for why the two indexes are not one fact told
        // twice.
        self.withheld_by_name.entry(name).or_insert(reason);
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
}
