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
//! Re-exports below preserve the legacy `super::mem::*` call
//! sites in `expr.rs` and `assignment.rs`. New code can also
//! import directly through `crate::hir_codegen::mem::index::*`
//! etc. when one specific helper is needed.

mod field;
mod index;
mod malloc_array;
mod struct_init;

pub(super) use field::{field, safe_field};
pub(in crate::hir_codegen) use index::cached_struct_field_gep;
pub(in crate::hir_codegen) use index::receiver_base_ptr;
pub(super) use index::{compute_index_gep, index};
pub(super) use malloc_array::malloc_array;
pub(super) use struct_init::struct_init;

#[cfg(test)]
mod tests;
