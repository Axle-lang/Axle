//! Transforms that decide what happens to a buffer or a reference count —
//! the acquisition of a container's backing store, the temporary that owns an
//! argument, the increment/decrement balance a `Shared` value must satisfy,
//! and the convention each parameter's reference count follows.
//!
//! Distinct from `drop_insertion` and `escape`, which decide *where* a value
//! lives: these decide what the emitted code must do about a value that
//! already has a tier.

mod alias_pair_journal;
mod arg_owner;
mod arm_ends;
mod caller_reach;
pub(crate) mod exception_message;
pub(crate) mod launched_parts;
pub mod materialize_temps;
pub mod own_arg_temps;
pub(crate) mod owning_tuples;
pub(crate) mod param_keeps;
pub(crate) mod param_rc_convention;
pub(crate) mod payload_binder_move;
pub mod ptr_offset;
pub(crate) mod rebound_shared_params;
pub mod refcount_balance;
pub(crate) mod result_alias;
pub(crate) mod retention;
pub(crate) mod returned_choice;
pub(crate) mod slot_tables;
pub mod string_acquire;
pub(crate) mod string_array_release;
pub(crate) mod synth_destructors;

pub mod drop_insertion;
pub mod escape;
pub mod slot_class;
pub mod unzeroed_alloc;
