//! `arr[i]` lowering: the read path plus the GEP computation
//! `assignment::lvalue::lvalue_ptr` reuses, so the write side cannot drift.
//!
//! * [`read`] — the entry [`index`], a loader over the shared GEP dispatcher.
//! * [`gep`] — [`compute_index_gep`], shared by read and write (`Array<T, N>` is
//!   `[0, i]`, every other pointer wrapper a flat `[i]`), with the `Checked`
//!   bounds guard.
//! * [`receiver`] — the GEP base pointer, routing `Local` / `Param` heap-pointer
//!   receivers through the per-block `heap_ptr_cache`.
//! * [`field_gep`] — the per-block-CSE struct-field GEP shared by field reads
//!   and lvalue writes.

mod bounds_trap;
mod field_gep;
mod gep;
mod length;
mod plan;
mod read;
mod receiver;

pub(crate) use bounds_trap::{emit_bounds_trap, IndexGuard};
pub(crate) use field_gep::cached_struct_field_gep;
pub(crate) use gep::{compute_index_gep, IndexAccess};
pub(crate) use length::{array_len, stamped_array_len};
pub(crate) use plan::{GepLabels, GepPlan};
pub(crate) use read::index;
pub(crate) use receiver::{place_base_ptr, receiver_base_ptr, tuple_element_place};
