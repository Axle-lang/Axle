//! Back-end-owned attribute glue over the kernel attribute mechanism.
//!
//! The mechanism of stamping an LLVM attribute lives in the L0 kernel
//! ([`axle_codegen_kernel::attributes`]): the `apply_fn_attr` /
//! `apply_param_attr` / `apply_return_attr` family behind the closed
//! [`axle_codegen_kernel::annotate::AttrKind`] enum, plus the integer-valued
//! `apply_fn_allocsize` / `apply_fn_memory_effect` /
//! `apply_param_dereferenceable` / `apply_param_align` functions. The
//! derivers under `optimization/attrs/**` call those directly.
//!
//! What stays on the codegen side, because the L0 kernel may not name an
//! Axle type, is the thin glue two modules here hold:
//!   - [`api::memory_effect_spec`] — maps Axle's `MemoryEffect` onto the
//!     kernel [`axle_codegen_kernel::annotate::MemoryEffectSpec`] and owns the
//!     skip-the-default policy.
//!   - [`names`] — the allocator `allockind` / `alloc-family` string
//!     attribute keys and Axle-specific family values.

pub mod api;
pub mod names;
