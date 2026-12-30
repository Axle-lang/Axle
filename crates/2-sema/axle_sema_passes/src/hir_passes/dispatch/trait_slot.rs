//! The body each type runs for each method of a trait.
//!
//! `sole_class_bodies` and `value_type_bodies` fill one table each: a class goes through
//! its run-time dispatch, and a value type has none. Both tables are asked the same way.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::TraitMethodIndex;

/// One method of a trait, as one type runs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct TraitSlot {
    pub(super) trait_id: TypeId,
    pub(super) method: TraitMethodIndex,
    pub(super) receiver: TypeId,
}

/// The bodies known for certain. A slot with none keeps its dynamic dispatch.
#[derive(Default)]
pub(super) struct TraitSlotBodies {
    bodies: HashMap<TraitSlot, FunctionId>,
}

impl TraitSlotBodies {
    pub(super) fn insert(&mut self, slot: TraitSlot, body: FunctionId) {
        self.bodies.insert(slot, body);
    }

    /// The body `receiver` runs for `method` of `trait_id`.
    pub(super) fn get(
        &self,
        trait_id: TypeId,
        method: TraitMethodIndex,
        receiver: TypeId,
    ) -> Option<FunctionId> {
        let slot = TraitSlot {
            trait_id,
            method,
            receiver,
        };
        self.bodies.get(&slot).copied()
    }
}
