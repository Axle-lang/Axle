//! `for (..) { if (..) { return; } a = b; }` — owners a loop may leave on one
//! storage.
//!
//! The loop's body is walked once, as its first turn. Which owners a later turn
//! confuses is the ledger's to prove ([`ReleaseLedger::owners_mixed_by_turns`]) over
//! the stores of one turn ([`stores`]). Their releases then move somewhere no turn
//! reaches:
//!
//! ```text
//! let held_b = b;  let held_a = a;        // ahead of the loop, never stored into
//! for (..) {
//!     if (..) { release(held_a); release(held_b); return; }
//!     a = b;                              // `a` and `b` release nothing
//! }
//! ```
//!
//! That is exact: each storage is released once, by a name that never leaves it,
//! at every exit of the block that declared its owner. It is refused where the
//! storage may leave the body under one of its names ([`leaving`]), or where the
//! snapshot has no place in the owner's block. Nobody releases the storage then.
//!
//! The snapshot goes ahead of the statement of the owner's block that holds the
//! loop, so a loop under an `if` or a `try` is asked about twice: around that
//! statement, where the snapshot may have a place, and at the loop, where a
//! storage still not held apart is given up.
//!
//! Entry: a statement about to be walked. Exit: no owner the turns of a loop may
//! mix holds a release when that loop is walked; the snapshots are declared in the
//! statement list ahead of it.
//!
//! [`ReleaseLedger::owners_mixed_by_turns`]: axle_sema_ownership::ledger::ReleaseLedger::owners_mixed_by_turns

pub(in super::super) mod leaving;
mod stores;
#[cfg(test)]
mod tests;

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;

use axle_hir::stmt::{HirForLoopStmt, HirStmt, HirStmtKind};

use axle_sema_facts::cfg::loop_parts::LoopParts;

use axle_sema_ownership::ledger::MixedOwner;

use self::stores::{LoopTurns, TurnStores};
use crate::hir_passes::memory::drop_insertion::bindings::split_store::SnapshotHandover;
use crate::hir_passes::memory::drop_insertion::ledger::rearm::{RearmSite, StoreReach};
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, LoanCause};
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// What becomes of a release no snapshot can take.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Unheld {
    /// The question was asked around a statement that holds the loop: the loop
    /// asks again when the walk reaches it.
    AsksAgain,
    /// The question was asked at the loop: nobody releases the storage.
    Lent,
}

impl Walker<'_> {
    /// Move the release of every owner a loop in `stmt` may leave on another's
    /// storage to a name declared in `out`, ahead of `stmt`.
    ///
    /// A `for` is left to [`Self::hold_apart_ahead_of_for`]: its header owns
    /// nothing until the walk files it.
    pub(in super::super) fn hold_apart_ahead_of(&mut self, stmt: &HirStmt, out: &mut Vec<HirStmt>) {
        if self.leaving_values.is_none() || matches!(stmt.kind, HirStmtKind::ForLoop(_)) {
            return;
        }
        let unheld = match LoopParts::of(&stmt.kind) {
            Some(_) => Unheld::Lent,
            None => Unheld::AsksAgain,
        };
        for turn in LoopTurns::of(self, stmt) {
            for mixed in self.releases.owners_mixed_by_turns(&turn) {
                self.hold_apart(&mixed, unheld, stmt.span, out);
            }
        }
    }

    /// [`Self::hold_apart_ahead_of`] for a `for` whose header is filed, `header`
    /// being the local it declares: nothing ahead of the loop can read that one.
    pub(in super::super) fn hold_apart_ahead_of_for(
        &mut self,
        parts: &HirForLoopStmt,
        header: Option<LocalId>,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        if self.leaving_values.is_none() {
            return;
        }
        let turn = TurnStores::of(self, LoopParts::of_for(parts));
        for mixed in self.releases.owners_mixed_by_turns(&turn) {
            let through_the_header = header
                .map(Backed::Local)
                .is_some_and(|header| mixed.owner == header || mixed.may_hold.contains(&header));
            match through_the_header {
                true => self.give_up(&mixed),
                false => self.hold_apart(&mixed, Unheld::Lent, span, out),
            }
        }
    }

    /// Hand the release `mixed` holds to a snapshot, or settle what `unheld`
    /// says when there is none.
    ///
    /// The owners whose storage it may hold are held apart with it: past the
    /// loop, a store that moves one of them off that storage would otherwise pass
    /// its release to `mixed`, which holds it only when a turn ran.
    fn hold_apart(
        &mut self,
        mixed: &MixedOwner<Backed>,
        unheld: Unheld,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        match (self.sites_of_the_snapshots(mixed), unheld) {
            (Some(sites), _) => {
                for (owner, site) in sites {
                    match self.hand_release_to_snapshot(owner, site, span, out) {
                        SnapshotHandover::Filed => {}
                        SnapshotHandover::Refused => {
                            self.lend_on_some_paths(owner, LoanCause::SnapshotRefused)
                        }
                    }
                }
                self.note_mixed(mixed);
            }
            (None, Unheld::Lent) => self.give_up(mixed),
            (None, Unheld::AsksAgain) => {}
        }
    }

    /// Release nothing through `mixed`. When its value may leave the body, it may
    /// leave with the storage of another owner, which then keeps no release either.
    fn give_up(&mut self, mixed: &MixedOwner<Backed>) {
        let others: &[Backed] = match self.may_leave_under_some_name(&mixed.owner) {
            true => &mixed.may_hold,
            false => &[],
        };
        for owner in others.iter().chain([&mixed.owner]) {
            if let Backed::Local(local) = owner {
                self.lend_on_some_paths(*local, LoanCause::TurnsNotHeldApart);
            }
        }
        self.note_mixed(mixed);
    }

    fn note_mixed(&mut self, mixed: &MixedOwner<Backed>) {
        if let Backed::Local(owner) = mixed.owner {
            self.mixed_by_turns.insert(owner);
        }
    }

    /// The block each snapshot is filed in, `None` when the storages cannot be
    /// held apart.
    ///
    /// An owner `mixed` may hold the storage of keeps its own release when its
    /// value may leave the body: whoever receives it releases it.
    fn sites_of_the_snapshots(
        &self,
        mixed: &MixedOwner<Backed>,
    ) -> Option<Vec<(LocalId, RearmSite)>> {
        if self.machine.is_machine() || self.may_leave_under_some_name(&mixed.owner) {
            return None;
        }
        mixed
            .may_hold
            .iter()
            .filter(|other| !self.may_leave_under_some_name(other))
            .chain([&mixed.owner])
            .filter(|owner| self.releases.holds_release(owner))
            .map(|owner| self.site_of_the_snapshot(owner))
            .collect()
    }

    fn site_of_the_snapshot(&self, owner: &Backed) -> Option<(LocalId, RearmSite)> {
        match owner {
            Backed::Local(local) if self.flag_of(*local).is_none() => {
                let site = self.rearm_site(*local, StoreReach::DeclaringBlock)?;
                Some((*local, site))
            }
            Backed::Local(_) | Backed::Param(_) | Backed::Field(..) => None,
        }
    }

    /// `true` when a name that reaches the storage of `owner` may give it away.
    fn may_leave_under_some_name(&self, owner: &Backed) -> bool {
        let Some(leaving) = self.leaving_values.as_ref() else {
            return false;
        };
        self.releases
            .names_reaching(owner)
            .iter()
            .any(|name| match name {
                Backed::Local(local) => leaving.contains(*local),
                Backed::Param(_) | Backed::Field(..) => false,
            })
    }
}
