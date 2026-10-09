//! Catalogue of LLVM function attributes for the runtime helpers
//! Axle's codegen emits (`axle_*`, `malloc` / `calloc` / `free`).
//!
//! Every per-symbol attribute decision is one keyed table: new attributes land
//! by adding a column to `RuntimeAttrSet` and a row to `CATALOG` in `catalogue`,
//! and the projection onto the kernel's attribute plan — plus the three doors
//! that attach it, `writes_nothing`, the one question the runtime-call door
//! asks of a row, and [`planned_runtime_attributes`], the reader an out-of-crate
//! guard compares against the declaration codegen emitted — is `plan`'s.
//!
//! The columns are `nounwind`, return-position `noalias`, `nofree`, `nosync`,
//! `willreturn`, `cold`, `speculatable`, `noinline`, `allocsize`, `allockind`,
//! `alloc_family`, `native_producer`, and the typed `memory(...)` summary —
//! that last one mapped onto the kernel spec by `memory_effect::memory_effect_spec`.
//!
//! `noreturn` is deliberately not among them: which helpers end the process is
//! `abi::never_returns`'s, shared with the runtime's own declarations, and a
//! column here would be a second answer to a question already settled.

mod catalogue;
#[cfg(test)]
mod hoist_tests;
mod plan;

pub use plan::planned_runtime_attributes;
pub(crate) use plan::restamp_folded;
pub(in crate::hir_codegen) use plan::{
    apply, apply_if_native_producer, apply_if_readonly_query, writes_nothing,
};
