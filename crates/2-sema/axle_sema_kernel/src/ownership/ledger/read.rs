//! The questions the ledger answers without changing it.
//!
//! A producer asks these to find out what it is entitled to emit — who holds a
//! backing's release, what shape that release takes, whether the storage is
//! spoken for elsewhere. None of them mints a backing: a name the ledger has
//! never seen answers `None` rather than being interned by the act of being
//! asked about.

use std::hash::Hash;

use super::super::backing::BackingId;
use super::ReleaseLedger;

impl<K: Eq + Hash + Clone, P, R> ReleaseLedger<K, P, R> {
    /// The backing `name` reaches, or `None` when it was never seen.
    pub fn backing_of(&self, name: &K) -> Option<BackingId> {
        self.backings.find(name)
    }

    /// The backing `id` denotes now: itself, unless a merge since folded it
    /// into another.
    ///
    /// A caller keeping a side table keyed by [`BackingId`] reads it through
    /// this, so an entry filed before an [`Self::alias`] still answers for the
    /// merged storage instead of going silent.
    pub fn resolve(&self, id: BackingId) -> BackingId {
        self.backings.resolve(id)
    }

    /// Every name that reaches the storage `name` reaches, `name` among them,
    /// in the order they first reached it; empty for a name never seen.
    ///
    /// "Who else still names this value" is asked here rather than of a set
    /// kept beside the ledger, so the answer is the identity the release is
    /// filed by: a store that moved a name off the backing has taken it out.
    pub fn names_reaching(&self, name: &K) -> &[K] {
        match self.backings.find(name) {
            Some(backing) => self.backings.members(backing),
            None => &[],
        }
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

    /// Why a release written **against this name** happens outside the ledger,
    /// `None` when none was.
    ///
    /// [`Self::withheld_reason`] answers for the storage: after `let b = a` a
    /// `drop b` withholds the backing, and both names read back a reason
    /// because both reach storage somebody else releases. That is the right
    /// answer to "does this still owe a scope-exit release" and the wrong one
    /// to "does this release move when this name does". A reassignment needs
    /// the second: `drop a` releases whatever `a` holds when it runs, so it
    /// follows `a` onto its new storage — while a `drop b` stays where `b` is,
    /// and carrying it along would withhold a buffer that nothing then
    /// releases.
    pub fn withheld_reason_against(&self, name: &K) -> Option<&R> {
        self.withheld_by_name.get(name)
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
    ///
    /// The holder is the name the release was filed under, not a promise that
    /// the name still reaches that storage: a [`Self::rebind`] leaves the old
    /// backing filed under the name that left it, and [`Self::withdraw`] before
    /// the rebind is what hands the release to an alias instead. Whether a
    /// holder still reaches its storage is [`Self::holds_release`].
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
