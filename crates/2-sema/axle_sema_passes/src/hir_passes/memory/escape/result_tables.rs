//! What a call's result hands its consumer, built once for the escape row.
//!
//! Two readers share it. The escape walk asks the release side's door
//! ([`CallMoves::argument_holders`]) whether an awaited call's coroutine frame
//! takes an argument over; the handover stamp asks what a launch hands back.
//! Nothing here reads an escape verdict, so the tables are the same whether
//! they are built before the stamp or after it, and the two readers see one
//! answer.
//!
//! Entry: the program as the escape row finds it, `returns_owned_string`
//! stamped: without that verdict no `string` result is believed fresh, and a
//! launch returning one takes nothing over. Exit: owned tables; no HIR is
//! written.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::ReturnedStorage;

use axle_hir::program::HirProgram;

use axle_sema_facts::ownership::retention::OwnershipFacts;

use crate::hir_analyses::memory::launch_result::{ResultFacts, ResultProofs};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::{
    CalleeReturns, TraitDispatch,
};
use crate::hir_passes::memory::drop_insertion::program::returns_fresh;
use crate::hir_passes::memory::drop_insertion::CallMoves;

/// The per-callee result verdicts the escape row reads.
pub(in crate::hir_passes::memory::escape) struct ResultTables {
    /// What each function leaves its caller holding, by `FunctionId`.
    pub(in crate::hir_passes::memory::escape) returns_fresh: Vec<ReturnedStorage>,
    dispatch: TraitDispatch,
    results: ResultFacts,
}

impl ResultTables {
    /// The tables of `program`, read under `ownership`.
    pub(in crate::hir_passes::memory::escape) fn of(
        program: &HirProgram,
        ownership: &OwnershipFacts,
    ) -> Self {
        let dispatch = TraitDispatch::of(program);
        let returns_fresh = returns_fresh::compute(program, ownership, &dispatch);
        let sole_owner = returns_fresh::sole_owner_fids(&returns_fresh);
        Self {
            returns_fresh,
            dispatch,
            results: ResultFacts::proving(program, ownership, sole_owner),
        }
    }

    /// Whether a launch's value is its consumer's, under these tables.
    pub(in crate::hir_passes::memory::escape) fn proofs<'a>(
        &'a self,
        ownership: &'a OwnershipFacts,
    ) -> ResultProofs<'a> {
        self.results.proofs(ownership)
    }

    /// Whether a call hands its result over, as `drop_insertion` reads it.
    pub(in crate::hir_passes::memory::escape) fn callee_returns<'a>(
        &'a self,
        ownership: &'a OwnershipFacts,
    ) -> CalleeReturns<'a> {
        CalleeReturns {
            facts: ownership,
            proven: &self.returns_fresh,
            dispatch: &self.dispatch,
        }
    }

    /// Who holds a call argument once the call returns, read through the door
    /// `drop_insertion` files its releases from.
    pub(in crate::hir_passes::memory::escape) fn call_moves<'a>(
        &'a self,
        ownership: &'a OwnershipFacts,
        handle_classes: &'a HashMap<TypeId, FunctionId>,
    ) -> CallMoves<'a> {
        CallMoves {
            facts: ownership,
            results: self.proofs(ownership),
            handle_classes,
        }
    }
}
