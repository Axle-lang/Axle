//! `[a, b, c]` literals + `T[count]` / `T[count](value)` constructors.
//!
//! Two emission shapes:
//!
//! * `[a, b, c]` (HIR `ArrayInit`) — alloca on the stack, populate
//!   slot by slot, load as a basic value.
//! * `T[count](value)` (HIR `ArrayRepeat`) — heap-allocate via
//!   `build_array_malloc` and keep the buffer pointer as the SSA
//!   result. The fill phase then dispatches between a single
//!   `llvm.memset` intrinsic (when `value` is a byte-replicable
//!   constant) and an open-coded element loop (everything else).
//!
//! Split into per-concern submodules:
//! * [`init`]   — `[a, b, c]` slot-by-slot lowering
//! * [`repeat`] — `T[count](value)` orchestrator
//! * [`alloc`]  — buffer allocation (stack / calloc / malloc / huge)
//! * [`fill`]   — fill paths (memset fast path, loop fallback)
//! * [`layout`] — element byte size + alignment, the one answer every
//!   byte extent above is computed from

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
pub(in crate::hir_codegen) use repeat::array_repeat;

pub(in crate::hir_codegen) use alloc::{attach_alloc_align, attach_dereferenceable};
// The element-layout answers ([`layout`]) are reused outside this folder:
// by `mem::malloc_array` to fold a constant-count dynamic-array allocation
// to one literal byte size (LLVM rejects `mul`/`add` constant expressions
// in bitcode, so the header arithmetic must stay literal) and by
// `loops::idiom` to fold `count * sizeof(elem)` in the for-of-range
// memset fast path.
pub(in crate::hir_codegen) use layout::{elem_align_bytes, elem_size_bytes};
