//! Field / Index / StructInit / array-malloc lowering.
//!
//! Heap / stack / arena / shared allocation lives in
//! [`crate::hir_codegen::alloc`] — this module only handles
//! direct struct accesses, indexing, and the `malloc<T>(count)`
//! array helper.
//!
//! Split into sub-modules so each file stays focused on a
//! single piece of the read path:
//!
//! * [`field`] — `obj.field` and `obj?.field`.
//! * [`index`] — `arr[i]` plus the shared GEP computation reused
//!   by `lvalue::lvalue_ptr` for the write path. The
//!   per-block heap-pointer cache lives here too.
//! * [`struct_init`] — `StructName { f: v, … }` literal.
//! * [`malloc_array`] — `malloc<T>(count)` typed array allocation.
//! * [`frame_buffer`] — the same buffer when sema placed it in the frame
//!   instead: an entry-block slot with the header written at the site.
//! * [`array_size`] — the `header + count * sizeof(T)` byte arithmetic
//!   both heap-array paths share, and its overflow policy.
//! * [`array_alloc_guards`] — the runtime `count >= 0` refusal that runs
//!   ahead of that arithmetic, and the checked-allocation door every
//!   null-answering allocator goes through (the arena's slow path included).
//! * [`object_header`] — the header slots behind an object's user-visible
//!   pointer (refcount, array capacity/length, string length), and the libc
//!   allocation base of a dynamic array.
//! * [`prefetch`] — the software prefetch hint on a gather loop.
//! * [`reclaim_slot`] — releasing the element an overwrite displaces.
//!
//! The re-exports below expose every helper at the short
//! `super::mem::*` path so call sites in `expr.rs` and
//! `assignment.rs` can stay terse. Importing directly through
//! `crate::hir_codegen::mem::index::*` etc. is equally valid when
//! one specific helper is needed.

mod array_alloc_guards;
mod array_size;
mod field;
mod frame_buffer;
mod index;
mod malloc_array;
mod object_header;
pub(in crate::hir_codegen) mod prefetch;
mod realloc_guard;
pub(in crate::hir_codegen) mod reclaim_slot;
mod struct_init;

pub(in crate::hir_codegen) use array_alloc_guards::Refusal;
pub(in crate::hir_codegen) use array_size::{
    array_total_bytes, emit_checked_total_bytes, ArraySize, CountBound,
};
pub(super) use field::{field, safe_field};
pub(in crate::hir_codegen) use index::cached_struct_field_gep;
pub(super) use index::{
    array_len, compute_index_gep, index, stamped_array_len, GepPlan, IndexAccess,
};
pub(in crate::hir_codegen) use index::{emit_bounds_trap, IndexGuard};
pub(in crate::hir_codegen) use index::{place_base_ptr, receiver_base_ptr};
pub(super) use malloc_array::malloc_array;
pub(in crate::hir_codegen) use malloc_array::malloc_array_core;
pub(in crate::hir_codegen) use object_header::{dynamic_array_alloc_base, ObjectHeaders};
pub(super) use struct_init::struct_init;

#[cfg(test)]
mod tests;
