//! One body under the reclaim proof, and the walk that reads it.
//!
//! Entry: a function, the candidate places, and what its caller knows of the locals of
//! that body and of its callees. Exit: the finished [`OwnershipScan`], with the places it
//! refused and the names, the lends and the loops its caller still has to judge.
//!
//! The two proofs of `element_reclaim.rs` ask about different candidates and know
//! different things of a body. They describe it here, so neither spells the walk out.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::program::HirFunction;
use axle_hir::visitor::walk_hir_function;

use axle_sema_facts::ownership::sole_use_params::SoleUseParams;
use axle_sema_facts::place::escape::FrameEscapes;

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

use super::lent_array_params::LentArrayParams;
use super::owned_array_producers::OwnedArrayProducers;
use super::reclaim_proof::{OwnershipScan, Place};
use super::slot_values::SlotValues;

/// A body, the places it is asked about, and what is known around it.
pub(super) struct ScannedBody<'a> {
    pub(super) function: &'a HirFunction,
    pub(super) candidates: &'a HashSet<Place>,
    pub(super) callees: CalleeReturns<'a>,
    pub(super) owned_arrays: &'a OwnedArrayProducers,
    pub(super) lent_arrays: &'a LentArrayParams,
    /// The locals a slot may take over, each given one new value.
    pub(super) clean_temps: &'a HashSet<LocalId>,
    /// The `own` parameters a slot may take over.
    pub(super) own_params: &'a SoleUseParams,
    pub(super) escapes: &'a FrameEscapes,
    /// The names a `for` loop walks an array under, when the caller judges such a loop.
    pub(super) walked_arrays: HashSet<LocalId>,
}

impl<'a> ScannedBody<'a> {
    /// Walk the body once.
    pub(super) fn scan(self) -> OwnershipScan<'a> {
        let own_params = self.own_params.ids();
        let mut scan = OwnershipScan {
            candidates: self.candidates,
            callees: self.callees,
            owned_arrays: self.owned_arrays,
            lent_arrays: self.lent_arrays,
            slot_values: SlotValues::of(self.callees, self.clean_temps, own_params),
            rejected: HashSet::new(),
            body_returns_unit: matches!(self.function.return_type, HirType::Unit),
            at_body: true,
            escapes: self.escapes,
            named: Vec::new(),
            lent: Vec::new(),
            stored_here: HashSet::new(),
            walked_arrays: self.walked_arrays,
            walks: HashMap::new(),
        };
        walk_hir_function(&mut scan, self.function);
        scan
    }
}
