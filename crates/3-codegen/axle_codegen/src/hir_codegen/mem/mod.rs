//! Field / Index / StructInit / array-malloc lowering. Heap, stack, arena and
//! shared allocation lives in [`crate::hir_codegen::alloc`].
//!
//! * [`field`] — `obj.field` and `obj?.field`.
//! * [`index`] — `arr[i]`, plus the GEP computation `lvalue::lvalue_ptr` reuses
//!   for writes and the per-block heap-pointer cache.
//! * [`struct_init`] — `StructName { f: v, … }`.
//! * [`malloc_array`] — `malloc<T>(count)`; [`frame_buffer`] is the same buffer
//!   when sema placed it in the frame.
//! * [`array_size`] — the `header + count * sizeof(T)` arithmetic and its
//!   overflow policy; [`array_alloc_guards`] the `count >= 0` refusal ahead of
//!   it and the checked-allocation door for every null-answering allocator.
//! * [`object_header`] — the header slots behind an object's pointer, and a
//!   dynamic array's libc allocation base.
//! * [`prefetch`] — the software prefetch hint on a gather loop.
//! * [`reclaim_slot`] — releasing the element an overwrite displaces.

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
pub(in crate::hir_codegen) use malloc_array::{malloc_array_core, DataInit};
pub(in crate::hir_codegen) use object_header::{dynamic_array_alloc_base, ObjectHeaders};
pub(super) use struct_init::struct_init;

#[cfg(test)]
mod tests;
