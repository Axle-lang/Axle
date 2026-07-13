//! Field / Index / StructInit / array-malloc lowering.
//!
//! Heap / stack / arena / shared allocation lives in
//! [`crate::hir_codegen::allocation`] — this module only handles
//! direct struct accesses, indexing, and the `malloc<T>(count)`
//! array helper.
//!
//! Split into four sub-modules so each file stays focused on a
//! single piece of the read path:
//!
//! * [`field`] — `obj.field` and `obj?.field`.
//! * [`index`] — `arr[i]` plus the shared GEP computation reused
//!   by `assignment::lvalue_ptr` for the write path. The
//!   per-block heap-pointer cache lives here too.
//! * [`struct_init`] — `StructName { f: v, … }` literal.
//! * [`malloc_array`] — `malloc<T>(count)` typed array allocation.
//!
//! The re-exports below expose every helper at the short
//! `super::mem::*` path so call sites in `expr.rs` and
//! `assignment.rs` can stay terse. Importing directly through
//! `crate::hir_codegen::mem::index::*` etc. is equally valid when
//! one specific helper is needed.

mod field;
mod index;
mod malloc_array;
pub(in crate::hir_codegen) mod reclaim_slot;
mod struct_init;

pub(super) use field::{field, safe_field};
pub(in crate::hir_codegen) use index::cached_struct_field_gep;
pub(super) use index::{array_len, compute_index_gep, index};
pub(in crate::hir_codegen) use index::{field_receiver_base_ptr, receiver_base_ptr};
pub(super) use malloc_array::malloc_array;
pub(in crate::hir_codegen) use malloc_array::{
    array_total_bytes, dynamic_array_alloc_base, emit_checked_total_bytes, header_slot,
    malloc_array_core,
};
pub(super) use struct_init::struct_init;

#[cfg(test)]
mod tests;
