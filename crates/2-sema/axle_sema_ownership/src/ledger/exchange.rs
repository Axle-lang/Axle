//! A run of stores that permutes the storage its owners hold.
//!
//! `let t = a; a = b; b = t;` writes two owners and moves no release: `a` and
//! `b` each held one backing before the run, each holds one after it, and the
//! backings are the same two. Read one store at a time, the ledger sees `a` join
//! a backing `b` still releases, and passes the backing `a` left to `t`; read as
//! a whole, each owner releases what it holds, whether the run executed or not
//! and however many times.
//!
//! Entry: the stores of the run, in order, against the ledger as it stood before
//! the first. Exit: every written name reaches what it holds after the run, and
//! every owner is filed on its new backing; or a refusal, with nothing changed.

use std::hash::Hash;

use super::super::backing::BackingId;
use super::ReleaseLedger;

/// One store of a run: `name` takes the storage `of` reaches.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StoredName<K> {
    /// The name written.
    pub name: K,
    /// The name whose storage it takes.
    pub of: K,
}

/// The fewest stores that can trade two values.
const SHORTEST_EXCHANGE: usize = 2;

/// Whether a run of stores was an exchange.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Exchange {
    /// The owners traded their storage and each keeps one release.
    Settled,
    /// The run is not proven to be one: the ledger is as it was.
    Refused,
}

/// A name the run writes, and the backing it reaches once the run is over.
struct Written<K> {
    name: K,
    reaches: BackingId,
}

impl<K: Eq + Hash + Clone, P: PartialEq, R> ReleaseLedger<K, P, R> {
    /// Apply the shortest exchange `stores` opens with, and answer how many
    /// stores it took. `None` when it opens with none, and nothing changed: what
    /// follows an exchange is read against the names as it left them.
    #[must_use]
    pub fn settle_leading_exchange(&mut self, stores: &[StoredName<K>]) -> Option<usize> {
        (SHORTEST_EXCHANGE..=stores.len())
            .find(|length| self.exchange(&stores[..*length]) == Exchange::Settled)
    }

    /// Apply `run` as one move when it only permutes what its owners hold.
    ///
    /// Proven when at least two written names hold a release, their plans are
    /// the same, and the backings they reach after the run are the ones they
    /// reached before, each once. Any other written name must be a second name
    /// of filed storage, which owes nothing for what it leaves.
    pub(super) fn exchange(&mut self, run: &[StoredName<K>]) -> Exchange {
        let Some(written) = self.reached_after(run) else {
            return Exchange::Refused;
        };
        let (owners, others): (Vec<_>, Vec<_>) = written
            .into_iter()
            .partition(|written| self.holds_release(&written.name));
        let others_owe_nothing = others
            .iter()
            .all(|other| self.holder(&other.name).is_some());
        if !others_owe_nothing || !self.owners_trade_places(&owners) {
            return Exchange::Refused;
        }
        for written in owners.iter().chain(&others) {
            self.backings.settle(written.name.clone(), written.reaches);
        }
        for owner in owners {
            self.filed.insert(owner.reaches.index(), owner.name);
        }
        Exchange::Settled
    }

    /// The backing each name `run` writes reaches after its last store, or
    /// `None` when a store reads or writes a name the ledger never saw.
    fn reached_after(&self, run: &[StoredName<K>]) -> Option<Vec<Written<K>>> {
        let mut written: Vec<Written<K>> = Vec::new();
        for store in run {
            self.backing_of(&store.name)?;
            let reaches = match written.iter().find(|earlier| earlier.name == store.of) {
                Some(earlier) => earlier.reaches,
                None => self.backing_of(&store.of)?,
            };
            match written
                .iter_mut()
                .find(|earlier| earlier.name == store.name)
            {
                Some(earlier) => earlier.reaches = reaches,
                None => written.push(Written {
                    name: store.name.clone(),
                    reaches,
                }),
            }
        }
        Some(written)
    }

    /// `true` when `owners` end on the backings they started from, one each, all
    /// released the same way.
    fn owners_trade_places(&self, owners: &[Written<K>]) -> bool {
        let Some((first, rest)) = owners.split_first() else {
            return false;
        };
        let one_plan = rest
            .iter()
            .all(|owner| self.plan(&owner.name) == self.plan(&first.name));
        let each_reached_once = owners.iter().all(|owner| {
            let held = self.backing_of(&owner.name);
            let takers = owners.iter().filter(|taker| Some(taker.reaches) == held);
            takers.count() == 1
        });
        !rest.is_empty() && one_plan && each_reached_once
    }
}
