//! Centralised home for every LLVM-level optimisation hint axle_codegen emits.
//!
//! Three thematic buckets :
//!
//! * [`metadata`]   — per-instruction `!xxx` MD attachers
//!   (`tbaa`, `range_md`, `nonnull_md`, `invariant_md`,
//!   `dereferenceable_md`, `align_md`, `branch_weights`).
//! * [`attrs`]      — function-, parameter- and return-level attribute
//!   derivers (`fn_attrs`, `inline_hint`, `runtime_attrs`,
//!   `param_attrs`, `return_attrs`).
//! * [`intrinsics`] — module-level / FP / lifetime intrinsics
//!   (`fast_math`, `lifetime`, `assume`, `memcpy_inline`).
//!
//! `pub use` re-exposes each submodule at the short
//! `optimization::<name>::*` path.
//!
//! Tail-call emission (set_tail_call) lives directly on the call
//! site (see `expr::calls`).

pub mod attrs;
pub mod intrinsics;
pub mod metadata;

// Flat paths `optimization::range_md::...` alongside the nested
// `optimization::metadata::range_md::...`.
pub use attrs::{fn_attrs, inline_hint, param_attrs, return_attrs, runtime_attrs};
pub use intrinsics::{fast_math, lifetime};
// `align_md`, `distinct_md`, `noundef_md` and `range_md` are reached only via
// the full `metadata::*` path by their single call sites, so they are not
// re-exported at the short `optimization::*` path.
pub use metadata::{branch_weights, dereferenceable_md, invariant_md, nonnull_md, tbaa};
