//! Centralised home for every LLVM-level optimisation hint axle_codegen emits.
//!
//! Until P0 of the optimisation refonte (see
//! `.claude/audit/failures/AXLE_AUDIT_OPTIMISATION_COMPLET.md`) the
//! attribute / metadata logic was scattered across `param_attrs.rs`,
//! `inline_hint.rs`, `runtime_attrs.rs` and `loops/metadata.rs`.
//!
//! The scaffolding lives here so the rest of the audit (P1 → P6) can
//! drop new attribute deriver / metadata attacher modules into a
//! single namespace without churning the call sites again. **Every
//! sub-module ships empty during P0** — actual hint emission happens
//! in later phases.
//!
//! Layout mirrors the audit's §6 / §7 split:
//!
//! ```text
//!   optimization/
//!     llvm_attrs        — helper for adding string / enum attrs uniformly
//!     param_attrs/      — per-param derivers (nullness, aliasing, safety)
//!     fn_attrs          — function-level (cold/hot/inlinehint/noinline)
//!     runtime_attrs     — runtime-helper catalogue
//!     fast_math         — FpMode + builder hooks (3.1.14)
//!     tail_call         — site.set_tail_call (3.2.27, 3.3.14)
//!     branch_weights    — !prof attacher (3.1.5)
//!     tbaa              — TbaaTree + StructTbaa (3.1.1, 3.1.2)
//!     range_md          — !range on loaded scalars (3.1.3)
//!     invariant_md      — !invariant.load + @llvm.invariant.* (3.1.4, 3.1.10-11)
//!     nonnull_md        — !nonnull on loads (3.1.32, etc.)
//!     align_md          — !align on memory ops (3.1.18, 3.1.33)
//!     lifetime          — @llvm.lifetime.start/end (3.1.8, 3.1.9)
//! ```

pub mod align_md;
pub mod branch_weights;
pub mod fast_math;
pub mod fn_attrs;
pub mod invariant_md;
pub mod lifetime;
pub mod llvm_attrs;
pub mod nonnull_md;
pub mod param_attrs;
pub mod range_md;
pub mod runtime_attrs;
pub mod tail_call;
pub mod tbaa;
