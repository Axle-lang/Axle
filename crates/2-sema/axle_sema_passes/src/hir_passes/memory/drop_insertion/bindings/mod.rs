//! Per-binding ownership facts: which local names storage another name owns,
//! which a body gives away (and, for a move on some paths only, the flag that
//! says which), and which cleanup shape a binding needs.
//!
//! Entry: one body, read-only. Exit: name sets and classifications the walker reads
//! when it registers or withholds a release.

mod beyond_use;
pub(super) mod borrow_alias;
pub(super) mod call_moves;
mod call_positions;
pub(super) mod caller_owned_params;
pub(super) mod classify;
pub(super) mod departing;
pub(super) mod departure_doors;
pub(super) mod departure_kinds;
pub(super) mod door_marks;
pub(super) mod door_tally;
pub(super) mod doors_taken_out;
pub(super) mod drop_flags;
pub(super) mod explicit_free;
pub(super) mod flag_candidates;
pub(super) mod flag_in_place;
pub(super) mod flag_minting;
pub(super) mod flag_statements;
pub(super) mod flagged_stores;
pub(super) mod hand_release;
pub(super) mod moved_out;
pub(super) mod net_zero_alias;
pub(super) mod null_start;
pub(super) mod own_param_binding;
pub(super) mod own_params;
pub(super) mod owner_set;
pub(super) mod parked_locals;
pub(super) mod partly_owned_choice;
pub(super) mod read_past_store;
pub(super) mod reclaimable_ty;
pub(super) mod release_by_name;
pub(super) mod result_names;
pub(super) mod sole_use_temps;
pub(super) mod split_store;
pub(super) mod surrendered_scrutinees;
pub(super) mod transferred;
pub(super) mod value_positions;

#[cfg(test)]
mod owned_array_exit_tests;

#[cfg(test)]
mod owner_path_twin_tests;
