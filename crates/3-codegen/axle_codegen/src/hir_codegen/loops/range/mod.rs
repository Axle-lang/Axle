//! `for-of` / `for-in` over a `HirType::Range` iterable.
//!
//! Specialised loop lowering for the only iterable shape Axle
//! supports: a `RangeBinary` (`lo..hi` / `lo..=hi`).
//! Synthesises the canonical
//!   `induction = lo; while induction < hi { body; induction += 1; }`
//! pipeline directly, carrying the induction as a header φ rather than
//! an alloca — which is why it builds its own blocks instead of riding
//! [`super::HirLoopBuilder`]. It honours the same sema-stamped loop
//! payload, `HirLoopMeta::arena_per_iteration` included.
//!
//! ## Module map
//!
//! - [`plan`] — the stamped payload, and the two readings of the one
//!   signedness stamp the header compare and the induction step share.
//! - [`blocks`] — the basic blocks a loop opens, and where `continue` lands.
//! - [`lower`] — the orchestration: preheader, header φ, body, latch.
//! - [`body`] — one iteration's body and the arena scope it runs under.
//! - [`compare`] — the pattern unpacker and the header's bounds compare.
//! - [`latch`] — the induction step, the back-edge, and its loop metadata.

mod blocks;
mod body;
mod compare;
mod latch;
mod lower;
mod plan;

// The surface `loops::lower_for_of` builds against.
pub(in crate::hir_codegen) use lower::for_of_range;
pub(in crate::hir_codegen) use plan::RangeLoopPlan;
