//! The release a store re-arms in the block that declares the name it writes.
//!
//! Five stores give a value a release that the store's own block does not
//! owe, but the block that declares the stored name does, at its exit:
//!
//! | Store | Name filed | Module |
//! |---|---|---|
//! | a borrowed parameter's entry binding receives a value the body owns | the stored name | `bindings::caller_owned_params` |
//! | a name released by hand receives a new object | the stored name | `bindings::hand_release` |
//! | the displaced value passes to the second name that reaches it | the stored name, after the heir | `reclaim::alias_handoff` |
//! | a value other names still reach is split from the stored name | the snapshot, then the stored name | `bindings::split_store` |
//! | the displaced value waits for the tasks launched on it | the snapshot | `reclaim::joined_displaced` |
//!
//! Each is sound only where no path reaches that exit around the store: a path
//! that skipped it would release the old value, or a temp nothing wrote. That
//! guard is stated here once, in [`Walker::rearm_site`], and the filing door
//! [`Walker::rearm`] only takes the [`RearmSite`] the guard mints.
//!
//! Entry: the walk at the store, with the ledger and the scope stack where the
//! store's reclaim left them. Exit: the guard refused and nothing changed, or
//! the release is filed and registered in the declaring block.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::HirExpr;

use super::release::{Backed, ReleasePlan};
use super::scope::{ExitPaths, ScopeSerial};
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// Which stores the guard accepts besides a statement of the declaring block.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum StoreReach {
    /// A statement of the block that declares the stored name, and nothing
    /// else: control reaches every later statement of that block, and its exit,
    /// only by running the store.
    DeclaringBlock,
    /// Also a statement of `block`, entered straight from a hand release
    /// written there: the caller vouches that no jump out of `block` was walked
    /// since, and the guard asks that no handler is open, since a handler can
    /// resume after `block` with the release run and the store not.
    StraightFrom(ScopeSerial),
}

/// The block that declares a stored name, proven to owe the release the store
/// re-arms. Minted by [`Walker::rearm_site`] alone.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) struct RearmSite {
    scope: ScopeSerial,
}

#[cfg(test)]
impl RearmSite {
    /// The block the guard proved, for a test to compare against the frame it
    /// opened.
    pub(in super::super) fn scope(self) -> ScopeSerial {
        self.scope
    }
}

/// The name a re-armed release is filed under.
#[derive(Clone, Copy, Debug)]
pub(in super::super) enum RearmedName<'e> {
    /// The stored name, moved off the backing it reached onto fresh storage,
    /// its origin read off the stored `value` as a declaration's would be.
    StoredName { target: LocalId, value: &'e HirExpr },
    /// A temp the walker declared ahead of the store to hold the displaced
    /// value, which the walker itself took out of the name, released at the
    /// exits `paths` names.
    Snapshot { snapshot: LocalId, paths: ExitPaths },
}

impl Walker<'_> {
    /// The block a store into `target` re-arms a release in, or `None` when
    /// some path could reach its exit around the store.
    ///
    /// The block that declares `target` must still be open, and the store must
    /// be one of its statements — or, under [`StoreReach::StraightFrom`], a
    /// statement of the block a hand release was written in, with no handler
    /// open.
    pub(in super::super) fn rearm_site(
        &self,
        target: LocalId,
        reach: StoreReach,
    ) -> Option<RearmSite> {
        let declared_in = self.decl_scope.get(&target).copied()?;
        if !self.scope_is_open(declared_in) {
            return None;
        }
        let here = self.current_scope();
        let in_declaring_block = declared_in == here;
        let straight_from_a_release = match reach {
            StoreReach::DeclaringBlock => false,
            StoreReach::StraightFrom(block) => block == here && !self.exits.is_under_handler(),
        };
        (in_declaring_block || straight_from_a_release).then_some(RearmSite { scope: declared_in })
    }

    /// File the release `name` owes under `plan` in the block `site` proved,
    /// answering nothing: the ledger and the scope stack are the report.
    ///
    /// The stored name leaves the backing it reached for a fresh one, which
    /// keeps its own verdict, so a second name on the old value still releases
    /// what it released before.
    pub(in super::super) fn rearm(
        &mut self,
        site: RearmSite,
        name: RearmedName<'_>,
        plan: ReleasePlan,
    ) {
        match name {
            RearmedName::StoredName { target, value } => {
                self.releases.rebind(Backed::Local(target));
                self.file_release_in(target, Some(value), plan, site.scope);
            }
            RearmedName::Snapshot { snapshot, paths } => {
                self.file_release_acquired_in(snapshot, plan, site.scope, paths);
            }
        }
    }
}
