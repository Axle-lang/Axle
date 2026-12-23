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

use axle_hir::program::HirProgram;

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::OwnedStringProducers;

use crate::hir_analyses::memory::launch_result::{CalleeVerdicts, ResultProofs};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::TraitDispatch;
use crate::hir_passes::memory::drop_insertion::program::returns_fresh::{self, ReturnedStorage};
use crate::hir_passes::memory::drop_insertion::CallMoves;

/// The per-callee result verdicts the escape row reads.
pub(in crate::hir_passes::memory::escape) struct ResultTables {
    /// What each function leaves its caller holding, by `FunctionId.0`.
    pub(in crate::hir_passes::memory::escape) returns_fresh: Vec<ReturnedStorage>,
    /// The callees proven to hand back a fresh `string`.
    strings: OwnedStringProducers,
    /// The per-callee verdicts for every other value.
    callees: CalleeVerdicts,
}

impl ResultTables {
    /// The tables of `program`, read under `ownership`.
    pub(in crate::hir_passes::memory::escape) fn of(
        program: &HirProgram,
        ownership: &OwnershipFacts,
    ) -> Self {
        let dispatch = TraitDispatch::of(program);
        let returns_fresh = returns_fresh::compute(program, ownership, &dispatch);
        let strings = OwnedStringProducers::build(program);
        let callees = CalleeVerdicts::new(program, returns_fresh::sole_owner_fids(&returns_fresh))
            .with_future_field_launches(program, ownership, &strings);
        Self {
            returns_fresh,
            strings,
            callees,
        }
    }

    /// Whether a launch's value is its consumer's, under these tables.
    pub(in crate::hir_passes::memory::escape) fn proofs<'a>(
        &'a self,
        ownership: &'a OwnershipFacts,
    ) -> ResultProofs<'a> {
        ResultProofs {
            ownership,
            strings: &self.strings,
            callees: &self.callees,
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
