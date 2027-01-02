//! Who owns the objects of an array that a body gives away on some paths only.
//!
//! ```text
//!  let k = new Card[1];
//!  k[0] = new Card(4);
//!  if (c) { hand.cards = k; }      the field holds the objects
//!                                  on the other path, nobody but `k` does
//! ```
//!
//! The teardown proof (`elem_ownership.rs`) reads the body whole: the store gives the
//! objects a second holder, so it refuses `k`. But `k` is released under a drop flag, which
//! is clear only where the array was not given away. So the same proof is asked of a copy
//! of the body without the doors `k` leaves by (`bindings::doors_taken_out`).
//!
//! The answer is worth what the flag is: [`Walker::classify_array_element`] reads it for a
//! name whose value has one, and for no other.
//!
//! Entry: the body as folded, and its planned flags. Exit: the arrays whose slots a release
//! under their flag may empty.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::program::HirFunction;
use axle_hir::visitor::HirVisitMut;

use axle_sema_facts::ownership::clean_move_ins::clean_move_in_locals;

use crate::hir_passes::memory::drop_insertion::bindings::doors_taken_out::DoorsTakenOut;
use crate::hir_passes::memory::drop_insertion::bindings::drop_flags::DropFlags;
use crate::hir_passes::memory::drop_insertion::program::program_tables::ProgramTables;
#[cfg(doc)]
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

use super::body_values::BodyValues;
use super::elem_ownership::ElementFacts;
use super::placed_names::names_placed_in_slots;

/// The arrays of `f` that own what their slots hold wherever their flag is clear.
///
/// `proven` are the ones the proof cleared over the whole body: they need no second look.
pub(in super::super) fn arrays_owning_while_kept(
    f: &HirFunction,
    tables: &ProgramTables<'_>,
    flags: &DropFlags,
    proven: &HashSet<LocalId>,
) -> HashSet<LocalId> {
    let arrays = f.locals.iter().filter(|local| local.ty.is_dynamic_array());
    let flagged: HashSet<LocalId> = arrays
        .map(|local| local.id)
        .filter(|local| flags.is_member(*local) && !proven.contains(local))
        .collect();
    if flagged.is_empty() {
        return flagged;
    }

    let mut owners = owners_without_doors(f, tables, &flagged, |proof, kept| {
        proof.sole_object_owners(kept)
    });
    // A name in a literal of the array was told to keep its own release when `placed_names`
    // was asked: releasing the slots too would free its object twice.
    let callees = tables.callee_returns();
    owners.retain(|array| {
        let only_this = HashSet::from([*array]);
        flagged.contains(array) && names_placed_in_slots(f, &only_this, callees).is_empty()
    });
    owners
}

/// What `proof` answers for `f` once `names` leave it by no door.
pub(super) fn owners_without_doors(
    f: &HirFunction,
    tables: &ProgramTables<'_>,
    names: &HashSet<LocalId>,
    proof: impl FnOnce(ElementFacts<'_, '_>, &HirFunction) -> HashSet<LocalId>,
) -> HashSet<LocalId> {
    let mut kept = f.clone();
    let mut doors = DoorsTakenOut {
        doors: tables.departure_doors(None),
        names,
    };
    doors.visit_block(&mut kept.body);

    with_teardown_proof(&kept, tables, |facts| proof(facts, &kept))
}

/// What `ask` learns from the teardown proof of `f`, read as it is written.
pub(super) fn with_teardown_proof<Answer>(
    f: &HirFunction,
    tables: &ProgramTables<'_>,
    ask: impl FnOnce(ElementFacts<'_, '_>) -> Answer,
) -> Answer {
    let callees = tables.callee_returns();
    let values = BodyValues::of(f, tables.results);
    let clean_temps = clean_move_in_locals(f, callees.facts, &callees);
    ask(tables.teardown_proof(&values, &clean_temps))
}

#[cfg(test)]
#[path = "kept_arrays_tests.rs"]
mod tests;
