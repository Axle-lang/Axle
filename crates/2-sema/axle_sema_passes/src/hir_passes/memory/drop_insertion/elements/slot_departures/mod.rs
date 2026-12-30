//! The array fields an object leaves its slot of, for another owner.
//!
//! A destructor releases what the slots of an array field hold. An object read out of a
//! slot and given away is then released twice, by whoever took it and by the field:
//!
//! ```text
//!  eat(own t.nodes[0]);                 given to a callee
//!  let n = t.nodes[0]; h.node = n;      through a name
//!  h.node = t.first();                  through an accessor
//!  keep(mut t.nodes);                   by a callee that stores `a[1]` elsewhere
//! ```
//!
//! [`ValuePositions`] says where each value goes. This module relates every holder to
//! what it may hold, over the whole program, and closes the relation from each value that
//! is given away:
//!
//! ```text
//!  h.node = n      ──► Value(n) ──────────────► Field(Two.nodes)
//!  h.node = a[0]   ──► SlotOf(a) ─────────────► Field(Two.nodes)      a is t.nodes
//!  h.node = first  ──► Value(result of first) ► Field(Two.nodes)
//! ```
//!
//! What stays with the field: a value only looked at, one released by a `drop` of its
//! slot, which empties it, and one returned, until the caller gives it away in turn.
//!
//! A slot copied into a local array goes where that array goes, and an array `self` puts
//! back into the field its objects came from takes nothing away:
//!
//! ```text
//!  bigger[i] = self.items[i];  self.items = bigger;     `items` keeps its objects
//! ```
//!
//! Nor does a slot copied into another array field of the same object. That field releases
//! nothing, for its slot has two holders, and the two end together:
//!
//! ```text
//!  self.shown[0] = self.nodes[0];                       `nodes` keeps its object
//! ```
//!
//! Entry: the bodies as they were lowered, before any destructor is written. Exit: the
//! fields, with the value that costs each its objects. A relation blind to the order of
//! the statements and to the call it goes through names a field too many, which leaks.

mod flow;
mod scan;
#[cfg(test)]
mod tests;

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::verdict::FieldSlot;

use axle_hir::program::HirProgram;
use axle_hir::visitor::walk_hir_function;

use crate::hir_analyses::memory::launch_result::ResultFacts;
use crate::hir_passes::memory::drop_insertion::bindings::call_moves::CallMoves;
use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps::SoleUseTemps;
use crate::hir_passes::memory::drop_insertion::bindings::value_positions::{
    PositionFacts, ValuePositions,
};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;
use crate::hir_passes::memory::drop_insertion::program::returns_fresh;
use flow::ObjectFlow;
use scan::Scan;

/// An object that leaves a slot of `field` for another owner.
#[derive(Clone, Copy, Debug)]
pub(in crate::hir_passes) struct SlotDeparture {
    pub(in crate::hir_passes) field: FieldSlot,
    /// The body that gives it away.
    pub(in crate::hir_passes) function: FunctionId,
    /// The value it gives.
    pub(in crate::hir_passes) value: HirNodeId,
}

/// Every departure from a slot of an array field of `program`.
pub(in crate::hir_passes) fn slot_departures(
    program: &HirProgram,
    callees: CalleeReturns<'_>,
) -> Vec<SlotDeparture> {
    if !program.types.iter().any(|(_, def)| {
        def.declared_fields()
            .iter()
            .any(|field| field.ty.holds_objects_in_slots())
    }) {
        return Vec::new();
    }
    let sole_owner = returns_fresh::sole_owner_fids(callees.proven);
    let results = ResultFacts::proving(program, callees.facts, sole_owner);
    let facts = PositionFacts {
        calls: CallMoves {
            facts: callees.facts,
            results: results.proofs(callees.facts),
            handle_classes: &program.stdlib_handle_teardowns,
        },
        results: callees,
    };
    let mut flow = ObjectFlow::default();
    for function in program.functions.iter().filter(|f| f.is_rewritable_body()) {
        let temps = SoleUseTemps::of(function, callees.facts, &results.strings);
        let mut scan = Scan {
            program,
            callees,
            calls: facts.calls,
            function,
            positions: ValuePositions::of(function, facts, &temps),
            settled: HashSet::new(),
            flow: &mut flow,
        };
        walk_hir_function(&mut scan, function);
    }
    flow.departures()
}
