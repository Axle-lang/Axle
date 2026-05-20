//! Centralised home for every LLVM-level optimisation hint axle_codegen emits.
//!
//! Three thematic buckets :
//!
//! * [`metadata`]   — per-instruction `!xxx` MD attachers
//!   (`tbaa`, `range_md`, `nonnull_md`, `invariant_md`,
//!   `align_md`, `branch_weights`).
//! * [`attrs`]      — function- and parameter-level attribute derivers
//!   (`fn_attrs`, `inline_hint`, `runtime_attrs`, `param_attrs`).
//! * [`intrinsics`] — module-level / FP / lifetime intrinsics
//!   (`fast_math`, `lifetime`).
//!
//! `pub use` ré-expose chaque sous-module au chemin historique
//! `optimization::<name>::*` afin que tous les call sites existants
//! restent valides — la réorganisation est purement structurelle.
//!
//! Tail-call emission (set_tail_call) lives directly on the call
//! site (see `expr::calls`).

pub mod attrs;
pub mod intrinsics;
pub mod metadata;

// Backward-compatible flat paths : `optimization::range_md::...`
// keeps working alongside the new `optimization::metadata::range_md::...`.
pub use attrs::{fn_attrs, inline_hint, param_attrs, runtime_attrs};
pub use intrinsics::{fast_math, lifetime};
// `align_md` is a reserved-API helper with no current call sites
// (see its module docstring) — re-introduce it here the day a
// caller wants to import it at the short `optimization::align_md`
// path.
pub use metadata::{branch_weights, invariant_md, nonnull_md, range_md, tbaa};
