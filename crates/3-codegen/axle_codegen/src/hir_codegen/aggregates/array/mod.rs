//! `[a, b, c]` literals and `T[count]` / `T[count](value)` constructors.
//!
//! `[a, b, c]` (`ArrayInit`) allocas on the stack, fills slot by slot and loads
//! as a basic value. `T[count](value)` (`ArrayRepeat`) heap-allocates and keeps
//! the buffer pointer as the SSA result; the fill is one `llvm.memset` when
//! `value` is a byte-replicable constant, an open-coded element loop otherwise.
//! [`init`], [`repeat`], [`alloc`], [`fill`] and [`layout`] split those concerns;
//! [`layout`] is the one answer every byte extent is computed from.

mod alloc;
mod concat;
mod fill;
mod heap_init;
mod init;
mod layout;
mod repeat;

pub(in crate::hir_codegen) use concat::array_concat;
pub(in crate::hir_codegen) use heap_init::heap_array_init;
pub(in crate::hir_codegen) use init::array_init;
pub(in crate::hir_codegen) use repeat::{
    array_repeat, ArrayRepeatPlan, BufferLayout, InitialContent,
};

// Reused by `mem::malloc_array` and `loops::idiom` to fold a constant extent to
// one literal (LLVM rejects `mul`/`add` constant expressions in bitcode).
pub(in crate::hir_codegen) use layout::{elem_alignment, elem_size_bytes};
