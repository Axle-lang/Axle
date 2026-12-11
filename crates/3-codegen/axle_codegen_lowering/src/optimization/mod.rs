//! Centralised home for every LLVM-level optimisation hint the lowering emits.
//!
//! Three thematic buckets :
//!
//! * [`metadata`]   — per-instruction `!xxx` MD attachers
//!   (`tbaa`, `range_md`, `nonnull_md`, `invariant_md`,
//!   `dereferenceable_md`, `align_md`, `branch_weights`).
//! * [`attrs`]      — function-, parameter- and return-level attribute
//!   derivers (`inline_hint`, `runtime_attrs`,
//!   `param_attrs`, `return_attrs`).
//! * [`intrinsics`] — module-level / FP / lifetime intrinsics
//!   (`fast_math`, `lifetime`, `assume`, `memcpy_inline`).
//!
//! `pub(crate) use` re-exposes the submodules several callers reach at the short
//! `optimization::<name>::*` path; the others are reached by their full path.

pub(crate) mod attrs;
pub(crate) mod intrinsics;
pub(crate) mod metadata;

// Flat paths `optimization::inline_hint` alongside the nested
// `optimization::attrs::inline_hint`.
pub use attrs::runtime_attrs;
pub(crate) use attrs::{inline_hint, param_attrs, return_attrs};
pub(crate) use intrinsics::{fast_math, lifetime};
// The other `metadata` submodules (`align_md`, `noundef_md`, `range_md`, …) have
// one call site each and are reached by their full `metadata::*` path.
pub(crate) use metadata::{branch_weights, dereferenceable_md, invariant_md, nonnull_md, tbaa};
