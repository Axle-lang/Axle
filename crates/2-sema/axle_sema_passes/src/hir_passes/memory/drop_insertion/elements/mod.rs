//! Ownership of the objects held in `T[]` slots.
//!
//! Entry: the array locals of one body. Exit: the buffers whose slots solely
//! own their objects, which get the per-slot release their element owes
//! (`ArrayElementCleanup`: an object's, a trait's, a struct's); every other
//! appearance leaks rather than double-frees.
//!
//! `elem_ownership` answers the teardown question and `elem_disqualifier` walks
//! the body for a second name on one of its objects; `owned_array_producers` is
//! the per-callee verdict that lets a buffer a call hands back enter the same
//! proof. `element_reclaim` and its `reclaim_proof` answer the stricter one an
//! overwrite asks, where a release runs mid-scope and a second name would
//! dangle: `candidate_fields` says which fields are asked about, `scanned_body` walks one
//! body, and `element_losses` says what that body may lose meanwhile. Both questions read
//! `slot_values`, which says whether a slot may take a value over.
//!
//! `placed_names` is the other half of the teardown answer: the names a proven array
//! took the objects of, which leave through its slots (`bindings::departure_doors`).
//!
//! `kept_arrays` asks the teardown proof again of an array given away on some paths only,
//! for the release its drop flag guards.
//!
//! `slot_departures` names the array **fields** an object leaves its slot of, for the
//! destructor that would release it again.
//!
//! `slot_shapes` says which declared types hold slots that owe anything at all.
//! `param_elements` asks the same proof of an array parameter. `unique_array_params` is the
//! program verdict that every caller gave an `own` one a buffer whose objects it alone
//! held; `lent_array_params`, that a borrowed one leaves every object to its caller.
//! `payload_arrays` asks as much of every array an enum is built with.

pub(super) mod appearance_modes;
pub(super) mod array_aliases;
pub(super) mod body_values;
mod candidate_fields;
pub(super) mod deferred_buffer;
pub(super) mod elem_disqualifier;
pub(super) mod elem_ownership;
mod element_losses;
pub(super) mod element_reclaim;
pub(super) mod fresh_arrays;
pub(super) mod kept_arrays;
pub(super) mod lent_array_params;
#[cfg(test)]
mod lent_objects_tests;
#[cfg(test)]
mod lent_slot_tests;
#[cfg(test)]
mod named_slot_tests;
mod operand_runs;
pub(super) mod owned_array_producers;
pub(super) mod param_elements;
pub(super) mod payload_arrays;
pub(super) mod placed_names;
mod reclaim_lends;
pub(super) mod reclaim_proof;
#[cfg(test)]
mod reclaim_tests;
mod scanned_body;
pub(in crate::hir_passes) mod slot_departures;
pub(super) mod slot_shapes;
#[cfg(test)]
mod slot_store_twin_tests;
mod slot_values;
#[cfg(test)]
mod struct_slot_tests;
pub(super) mod taken_element;
#[cfg(test)]
mod task_slot_tests;
pub(super) mod unique_array_params;
mod unrowed_kinds;

#[cfg(test)]
mod element_twin_tests;
