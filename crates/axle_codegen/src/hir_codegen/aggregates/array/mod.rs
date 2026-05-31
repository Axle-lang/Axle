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

mod alloc;
mod fill;
mod init;
mod repeat;

pub(in crate::hir_codegen) use init::array_init;
pub(in crate::hir_codegen) use repeat::array_repeat;

// Public to other codegen modules (loops/idiom uses it to fold
// `count * sizeof(elem)` to a literal in the for-of-range memset
// fast path).
pub(in crate::hir_codegen) use fill::scalar_byte_size;

// The static element-storage byte size (pointer-aware, unlike
// `scalar_byte_size`) is reused by `mem::malloc_array` to fold a
// constant-count dynamic-array allocation to a single literal byte
// size — LLVM 18 no longer accepts `mul`/`add` constant expressions
// in bitcode, so the header arithmetic must stay literal.
pub(in crate::hir_codegen) use alloc::static_size_bytes;
