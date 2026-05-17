//! Centralised home for every LLVM-level optimisation hint axle_codegen emits.
//!
//! Previously the attribute / metadata logic was scattered across
//! `param_attrs.rs`, `inline_hint.rs`, `runtime_attrs.rs` and
//! `loops/metadata.rs`.
//!
//! The scaffolding lives here so new attribute deriver / metadata
//! attacher modules can drop into a single namespace without
//! churning the call sites again.
//!
//! Layout:
//!
//! ```text
//!   optimization/
//!     param_attrs/      — per-param derivers (nullness, aliasing)
//!     fn_attrs          — function-level (cold/hot/inlinehint/noinline)
//!     runtime_attrs     — runtime-helper catalogue
//!     fast_math         — FpMode + builder hooks
//!     branch_weights    — !prof attacher
//!     tbaa              — TbaaTree + StructTbaa
//!     range_md          — !range on loaded scalars
//!     invariant_md      — !invariant.load + @llvm.invariant.*
//!     nonnull_md        — !nonnull on loads
//!     align_md          — !align on memory ops
//!     lifetime          — @llvm.lifetime.start/end
//! ```
//!
//! Tail-call emission (set_tail_call) lives directly on the call
//! site (see `expr::calls`); the previous reserved `tail_call` stub
//! was retired.

pub mod align_md;
pub mod branch_weights;
pub mod fast_math;
pub mod fn_attrs;
pub mod inline_hint;
pub mod invariant_md;
pub mod lifetime;
pub mod nonnull_md;
pub mod param_attrs;
pub mod range_md;
pub mod runtime_attrs;
pub mod tbaa;
