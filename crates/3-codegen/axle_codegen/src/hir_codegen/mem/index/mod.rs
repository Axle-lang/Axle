//! `arr[i]` lowering — read path + shared GEP computation reused by
//! `assignment::lvalue::lvalue_ptr` so the write side can't drift.
//!
//! Split by concern:
//!
//! * [`read`] — the read entry [`index`], a thin loader over the
//!   shared GEP dispatcher.
//! * [`gep`] — [`compute_index_gep`], the dispatcher shared by the
//!   read and write paths (`Array<T, N>` → `[0, i]`; every other
//!   pointer wrapper → flat `[i]`), plus the `Checked` bounds guard.
//! * [`receiver`] — [`receiver_base_ptr`], which resolves the GEP
//!   base pointer and routes `Local` / `Param` heap-pointer receivers
//!   through the per-block `heap_ptr_cache`.
//! * [`field_gep`] — [`cached_struct_field_gep`], the per-block-CSE
//!   struct-field GEP builder shared by field reads and lvalue writes.

mod field_gep;
mod gep;
mod length;
mod plan;
mod read;
mod receiver;

pub(in crate::hir_codegen) use field_gep::cached_struct_field_gep;
pub(in crate::hir_codegen) use gep::{compute_index_gep, IndexAccess};
pub(in crate::hir_codegen) use length::{
    array_len, emit_bounds_trap, stamped_array_len, IndexGuard,
};
pub(in crate::hir_codegen) use plan::GepPlan;
pub(in crate::hir_codegen) use read::index;
pub(in crate::hir_codegen) use receiver::{field_read_base_ptr, place_base_ptr, receiver_base_ptr};
