//! Which owners the turns of a loop may leave on another's storage.
//!
//! A loop body is read once, against the ledger as it stands at the loop's head.
//! That reading is true of the first turn only: after `a = b;` the next turn
//! starts with both names on one storage, and an exit written above the store
//! releases it twice.
//!
//! ```text
//!               a ──► A      b ──► B
//!  turn 1       return: release(a), release(b)     A and B, once each
//!               a = b
//!               a ──► B      b ──► B
//!  turn 2       return: release(a), release(b)     B twice, A never
//! ```
//!
//! An exchange is the exception: whatever the number of turns, each owner holds
//! one storage and releases it. It stops being one when another store mixes a
//! storage it trades, or when a store reads a name bound ahead of the loop, which
//! is a second name of one owner on the first turn and of another on the next.
//!
//! Entry: the ledger at the loop's head, and the stores between names one turn
//! runs. Exit: the owners a release may not go through; the ledger is untouched.
//! "Conservative" means an owner too many: the consumer moves its release or
//! gives it up, and never runs it twice.

use std::collections::BTreeSet;
use std::hash::Hash;
use std::mem;

use super::super::backing::{BackingId, Backings};
use super::exchange::StoredName;
use super::ReleaseLedger;

/// An owner a release may not go through once the loop has run a turn.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MixedOwner<K> {
    pub owner: K,
    /// The owners whose storage it may hold by then. Giving its value away gives
    /// one of theirs away.
    pub may_hold: Vec<K>,
}

/// One turn played over a copy of the ledger.
struct Turn<'h, K, P, R> {
    /// The ledger at the loop's head.
    head: &'h ReleaseLedger<K, P, R>,
    ledger: ReleaseLedger<K, P, R>,
    /// The storages some store may confuse, collapsed onto each other.
    mixed: Backings<BackingId>,
    /// The storages each exchange of the turn trades.
    trades: Vec<Vec<BackingId>>,
}

impl<K: Eq + Hash + Clone, P: PartialEq + Clone, R: Clone> ReleaseLedger<K, P, R> {
    /// The owners that may hold another storage than their own on a later turn of
    /// a loop, `runs` being the stores between names of one turn: a release
    /// through one of them is right on the first turn only.
    ///
    /// The stores of one run follow each other with nothing between them, which
    /// is what an exchange asks for; a store that may not take part in one is a
    /// run of its own.
    ///
    /// An owner no store writes is never one of them, whoever else reaches its
    /// storage: it holds that storage on every turn.
    pub fn owners_mixed_by_turns(&self, runs: &[Vec<StoredName<K>>]) -> Vec<MixedOwner<K>> {
        let mut turn = Turn {
            head: self,
            ledger: self.clone(),
            mixed: Backings::new(),
            trades: Vec::new(),
        };
        for run in runs {
            turn.play(run);
        }
        for store in runs.iter().flatten() {
            turn.mix_what_a_second_name_reads(&store.of);
        }
        turn.mix_what_trades_carry();
        let mut owners: Vec<MixedOwner<K>> = Vec::new();
        for store in runs.iter().flatten() {
            let owner = &store.name;
            let known = owners.iter().any(|mixed| mixed.owner == *owner);
            if known || !self.holds_release(owner) {
                continue;
            }
            let others = turn.storages_a_later_turn_may_give(owner);
            if !others.is_empty() {
                owners.push(MixedOwner {
                    owner: owner.clone(),
                    may_hold: self.owners_of(&others),
                });
            }
        }
        owners
    }

    fn owners_of(&self, storages: &[BackingId]) -> Vec<K> {
        storages
            .iter()
            .flat_map(|storage| self.backings.members(*storage))
            .filter(|name| self.holds_release(name))
            .cloned()
            .collect()
    }
}

impl<K: Eq + Hash + Clone, P: PartialEq, R> Turn<'_, K, P, R> {
    /// Run the stores of `run`, each exchange among them as one move.
    fn play(&mut self, run: &[StoredName<K>]) {
        let mut ahead = run;
        while let Some((store, after)) = ahead.split_first() {
            ahead = match self.ledger.settle_leading_exchange(ahead) {
                Some(length) => {
                    let (traded, after) = ahead.split_at(length);
                    self.note_trade(traded);
                    after
                }
                None => {
                    self.copy(store);
                    after
                }
            };
        }
    }

    /// `store` gives its name the storage of another: from the next turn on,
    /// what the name held and what it took are one question.
    ///
    /// A name the loop's head does not know is bound again on every turn, and
    /// mixes nothing.
    fn copy(&mut self, store: &StoredName<K>) {
        let outlives_the_turn = self.head.backing_of(&store.name).is_some();
        let left = self.ledger.backing_of(&store.name);
        let _ = self.ledger.repoint(store.name.clone(), store.of.clone());
        let taken = self.ledger.backing_of(&store.name);
        if let (true, Some(left), Some(taken)) = (outlives_the_turn, left, taken) {
            let _ = self.mixed.union(left, taken);
        }
    }

    fn note_trade(&mut self, traded: &[StoredName<K>]) {
        let storages: BTreeSet<BackingId> = traded
            .iter()
            .filter_map(|store| self.ledger.backing_of(&store.name))
            .collect();
        self.trades.push(storages.into_iter().collect());
    }

    /// Mix the two storages a store reads through `name`, when the turn moved it
    /// from one owner to another.
    fn mix_what_a_second_name_reads(&mut self, name: &K) {
        let storage_of_owner = |ledger: &ReleaseLedger<K, P, R>| {
            let owner = ledger.holder(name)?;
            self.head.backing_of(owner)
        };
        let owners = (storage_of_owner(self.head), storage_of_owner(&self.ledger));
        if let (Some(first), Some(next)) = owners {
            let _ = self.mixed.union(first, next);
        }
    }

    /// An exchange carries a mixed storage to every owner it trades with, and a
    /// storage it mixed may be one the next exchange trades.
    fn mix_what_trades_carry(&mut self) {
        let mut trades = mem::take(&mut self.trades);
        loop {
            let (carrying, pure): (Vec<_>, Vec<_>) = trades
                .into_iter()
                .partition(|trade| trade.iter().any(|storage| self.is_mixed(*storage)));
            if carrying.is_empty() {
                return;
            }
            for trade in carrying {
                for pair in trade.windows(2) {
                    let _ = self.mixed.union(pair[0], pair[1]);
                }
            }
            trades = pure;
        }
    }

    fn is_mixed(&self, storage: BackingId) -> bool {
        self.storages_mixed_with(storage).len() > 1
    }

    fn storages_mixed_with(&self, storage: BackingId) -> &[BackingId] {
        match self.mixed.find(&storage) {
            Some(group) => self.mixed.members(group),
            None => &[],
        }
    }

    /// The storages of the loop's head `owner` may hold instead of its own. One
    /// the turn makes does not count: the store that takes it releases the storage
    /// it replaces.
    fn storages_a_later_turn_may_give(&self, owner: &K) -> Vec<BackingId> {
        let Some(own) = self.head.backing_of(owner) else {
            return Vec::new();
        };
        self.storages_mixed_with(own)
            .iter()
            .copied()
            .filter(|storage| *storage != own && !self.head.backings.members(*storage).is_empty())
            .collect()
    }
}
