//! HIR-mutating passes — the transforms that fold constants, promote stack
//! allocations, inline trivial helpers, classify parameter / local slot kinds.
//! Each pass mutates the `HirProgram` in place and runs after the lower /
//! sema-check phase.
//!
//! # The folders
//!
//! A folder names **what its passes rewrite**, per CONV-018: [`dispatch`] which
//! body a call reaches, [`idioms`] a multi-statement source shape fused into one
//! operation, [`loops`] what a loop's shape permits, [`memory`] what happens to
//! an object, its slot or a reference count, [`numeric`] an arithmetic or
//! comparison shape, [`nullability`] a `Nullable<T>` narrowed to `T`,
//! [`redundancy`] work that need not be redone, [`concurrency`] a machine
//! rewritten into a coroutine, and [`reach`] the bodies the program's entry
//! cannot reach, dropped before the passes that walk the whole program.
//!
//! Every module a folder holds is re-exported below, so its path through the phase is
//! unchanged: `hir_passes::dce` reaches `redundancy/dce.rs` wherever the folder
//! has put it.

pub mod concurrency;
pub mod dispatch;
pub mod idioms;
pub mod loops;
pub mod memory;
pub mod nullability;
pub mod numeric;
pub mod redundancy;

pub(crate) mod branch_outline;
pub mod config;
pub(crate) mod outlining;
pub(crate) mod reach;
pub(crate) mod temp_local;
pub(crate) use axle_sema_core::transform;
pub mod transforms_schedule;
pub(crate) mod write_effects;

pub use concurrency::machine_lowering;
pub(crate) use concurrency::{lent_arguments, machine_clone, native_launch};
pub use dispatch::{bound_dispatch, ctor_inline, factory_inline, inline_trivial, param_passing};
pub use idioms::{array_idioms, gather_addresses, gather_literal, upsert_idiom};
pub(crate) use loops::for_of_range_end;
pub use loops::{auto_vectorize, gather_prefetch, licm, monotonic_break, self_tail_call};
pub use redundancy::{cse, dce};

pub(crate) use memory::launched_parts;
pub(crate) use memory::owning_tuples;
pub(crate) use memory::param_keeps;
pub(crate) use memory::param_rc_convention;
pub(crate) use memory::payload_binder_move;
pub(crate) use memory::rebound_shared_params;
pub(crate) use memory::result_alias;
pub(crate) use memory::retention;
pub(crate) use memory::returned_choice;
pub(crate) use memory::string_array_release;
pub(crate) use memory::synth_destructors;
pub use memory::{
    drop_insertion, escape, materialize_temps, own_arg_temps, ptr_offset, refcount_balance,
    slot_class, string_acquire, unzeroed_alloc,
};

pub(crate) use nullability::local_nullability;
pub use nullability::safe_field_narrow;

pub use numeric::{abs_idiom, const_fold, peephole, return_widening, strength_reduce};

pub(crate) use temp_local::{mint_seed, LocalMinter};
