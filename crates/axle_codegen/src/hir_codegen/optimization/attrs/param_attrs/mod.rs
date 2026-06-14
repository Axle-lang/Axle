//! Per-parameter LLVM attribute derivers, split by category:
//!
//!   - [`annotated`] — the `noalias` applier; reads the sema-stamped
//!                     `abi_attrs.noalias` (the source `@noalias`
//!                     annotation OR-ed with the structural
//!                     lone-`own`-pointer rule decided in
//!                     `axle_sema::hir_analyses::param_abi_attrs`).
//!   - [`nullness`]  — `nonnull`, `dereferenceable(N)`, `noundef`
//!                     derived from pointer-non-null evidence.
//!
//! Both modules run side-by-side in `functions::declare`; they emit
//! non-overlapping attribute sets.

pub mod annotated;
pub mod nullness;
