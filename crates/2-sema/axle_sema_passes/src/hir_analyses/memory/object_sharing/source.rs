//! How the value entering an owning place is known: handed over, or read from
//! somewhere that keeps holding it.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{HirExpr, StorageOrigin};
use axle_hir::program::HirFunction;

use axle_sema_facts::ownership::clean_move_ins::clean_move_in_locals;
use axle_sema_facts::ownership::provenance::{MoveInPremises, Premises};
use axle_sema_ownership::provenance::StorageProvenance;
use axle_sema_ownership::sharing::Source;

use super::places::OwningPlace;
use crate::hir_analyses::memory::CalleeReturns;

/// What is known about the values one function stores.
pub(super) struct StoredValues<'a> {
    /// What each call hands its caller — the answer `drop_insertion` reads, so
    /// a store is a unique transfer here exactly when the caller's release of
    /// the same call is owed there.
    callees: CalleeReturns<'a>,
    /// Locals given one new value that is moved in at most once.
    clean_temps: HashSet<LocalId>,
    own_params: HashSet<ParamId>,
}

impl<'a> StoredValues<'a> {
    pub(super) fn of(function: &HirFunction, callees: CalleeReturns<'a>) -> Self {
        Self {
            callees,
            clean_temps: clean_move_in_locals(function, callees.facts, &callees),
            own_params: function.own_params().map(|param| param.id).collect(),
        }
    }

    /// The source of `value`, read as the right-hand side of a store: a unique
    /// transfer, or a read whose place is the second holder.
    pub(super) fn source_of(&self, value: &HirExpr) -> Source<OwningPlace> {
        let value = value.peel_transparent();
        let premises = MoveInPremises {
            clean_temps: &self.clean_temps,
            own_params: &self.own_params,
            literals: self.callees,
        };
        match premises.provenance_of(value) {
            StorageProvenance::HandedOver => Source::Moved,
            provenance if provenance.moves_in() => Source::Fresh,
            _ => Source::Place(Self::place_read_by(value)),
        }
    }

    /// The place that keeps holding `value` after a store of it.
    fn place_read_by(value: &HirExpr) -> OwningPlace {
        match value.storage_origin() {
            StorageOrigin::Call(_) => OwningPlace::CallResult,
            _ => OwningPlace::read_by(value).unwrap_or(OwningPlace::Unproven),
        }
    }
}
