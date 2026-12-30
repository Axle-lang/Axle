//! The read side of the release ledger: what a backing's filed release says,
//! asked by the emit sites after the filing door has decided it.
//!
//! Entry: the walker's ledger as the filing door left it. Exit: nothing is
//! filed or revoked here; every answer is a projection of one filed plan.
//! [`Walker::close_releases`] is the one door that takes the ledger, for the
//! audit: the walker holds an empty one afterwards, and no query follows it.

use std::mem;

use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::positions::FieldIndex;

use axle_sema_ownership::close::Closed;
use axle_sema_ownership::ledger::ReleaseLedger;

use super::{Backed, CarriedField, ReleasePlan, Withheld};
use crate::hir_analyses::alloc_routing::ArrayBufferDrop;
use crate::hir_passes::memory::drop_insertion::program::closure_env::ClosureEnvDrop;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// The ledger's closing answer, in the names this pass files — see
    /// [`ReleaseLedger::close`].
    ///
    /// The ledger is taken rather than borrowed: the answer is the walk's last
    /// word, so the report and the ledger it came from cannot come to disagree
    /// afterwards.
    pub(in crate::hir_passes::memory::drop_insertion) fn close_releases(
        &mut self,
    ) -> Closed<Backed> {
        mem::replace(&mut self.releases, ReleaseLedger::new()).close()
    }

    /// `true` when this storage is released outside this scope's cleanup — a
    /// move into a callee, a user's own `free`, an `own ↔ Shared` transition.
    pub(in crate::hir_passes::memory::drop_insertion) fn released_elsewhere(
        &self,
        local: LocalId,
    ) -> bool {
        self.releases.is_withheld(&Backed::Local(local))
    }

    /// `true` when an `own ↔ Shared<T>` transition reclaimed this storage in
    /// its own lowering.
    ///
    /// The one withholding a strong-refcount binding honours. Its aliases are
    /// exactly-*balanced*, so a move is a borrow and its dec still stands; a
    /// transition is a genuine consumption and the dec would double-free.
    pub(in crate::hir_passes::memory::drop_insertion) fn consumed_by_transition(
        &self,
        local: LocalId,
    ) -> bool {
        matches!(
            self.releases.withheld_reason(&Backed::Local(local)),
            Some(Withheld::TransitionConsumed)
        )
    }

    /// The release filed against `local`'s backing, whoever filed it.
    pub(in crate::hir_passes::memory::drop_insertion::ledger) fn release_plan(
        &self,
        local: LocalId,
    ) -> Option<&ReleasePlan> {
        self.releases.plan(&Backed::Local(local))
    }

    /// The tier-aware buffer plan of a `DropArray` binding, `None` for every
    /// other shape.
    pub(in crate::hir_passes::memory::drop_insertion) fn buffer_plan(
        &self,
        local: LocalId,
    ) -> Option<ArrayBufferDrop> {
        self.release_plan(local).and_then(ReleasePlan::as_buffer)
    }

    /// The env-teardown layout of a `DropClosureEnv` binding — the field types
    /// codegen GEPs and the co-owned `Shared<T>` fields it decrements before
    /// freeing the buffer.
    ///
    /// Cloned, so the emit site can keep mutating the walker while it builds
    /// the statement.
    pub(in crate::hir_passes::memory::drop_insertion) fn closure_env_layout(
        &self,
        local: LocalId,
    ) -> Option<ClosureEnvDrop> {
        self.release_plan(local)
            .and_then(ReleasePlan::as_closure_env)
    }

    /// The class whose destructor a `StackDtor` binding runs, a clearing one
    /// included, `None` for every other shape.
    pub(in crate::hir_passes::memory::drop_insertion) fn stack_dtor_class(
        &self,
        local: LocalId,
    ) -> Option<TypeId> {
        self.release_plan(local)
            .and_then(ReleasePlan::as_stack_dtor)
    }

    /// The fields a `StackDtor` binding empties before its destructor runs —
    /// the ones its literal carries for their own owners — empty for every
    /// other shape.
    ///
    /// Copied out, so the emit site can keep mutating the walker while it
    /// builds the stores.
    pub(in crate::hir_passes::memory::drop_insertion) fn stack_dtor_carried(
        &self,
        local: LocalId,
    ) -> Vec<CarriedField> {
        self.release_plan(local)
            .map(|plan| plan.carried_fields().to_vec())
            .unwrap_or_default()
    }

    /// The flag set while field `index` of the struct `local` still holds the
    /// value its literal carried, when a store can take that field over.
    ///
    /// Read from the plan the exit empties the field by, so a store updates
    /// exactly the flag that exit reads; a struct whose release is not filed
    /// has no exit to tell, and answers `None`.
    pub(in crate::hir_passes::memory::drop_insertion) fn still_carried_flag(
        &self,
        local: LocalId,
        index: FieldIndex,
    ) -> Option<LocalId> {
        self.release_plan(local)?
            .carried_fields()
            .iter()
            .find(|field| field.index == index)
            .and_then(|field| field.still_carried)
    }
}
