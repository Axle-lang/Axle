//! Stamp `idx_signedness` on every `HirIndexExpr` and `signedness` on
//! every `HirRangeBinary`. The per-local non-negativity set computed
//! first is the internal seed for those two stamps; the per-expression
//! / per-range stamps are what codegen consumes.
//!
//! Computing non-negativity here keeps the decision out of codegen:
//! codegen reads the stamped per-expression / per-range variants
//! exhaustively and holds no mutable ephemeral state ("codegen reads,
//! sema decides").
//!
//! # Propagation rule
//!
//! A local is non-negative when its declaration init is a literal
//! ≥ 0 (or it is a for-of induction over `lo..hi` whose `lo` is a
//! literal ≥ 0 — the only loop-induction form seeded) AND no later
//! write touches it. Any write — `Assign` / `Compound` / `IncDec`
//! (including one nested in a write target such as `arr[i = -1] = …`)
//! or `&local` — unconditionally demotes the local; the pass is
//! single-pass and value-flow-blind, so it never reasons about the
//! value an assignment produces.
//!
//! Anything else stays `false`. A wider non-negativity proof
//! (positive arithmetic ops, monotonic loop induction, value-aware
//! re-assignment) is out of scope for this single-pass approximation.
//!
//! A slot typed with a window whose floor is `>= 0` (`i32<0..28>`) that the body
//! never writes is non-negative too, from its declaration alone
//! ([`window_seed`]); the window is a premise every store into the slot paid for.
//! The pass runs before the value-range interpretation, so an interval is no
//! source here.
//!
//! The pass is split in three parts, each in its own file:
//!   * [`nonneg`] — the collector that computes the per-fn set.
//!   * [`window_seed`] — the bounded slots proven by their window.
//!   * [`stamp`] — the second walk that writes the variants.

mod nonneg;
mod run;
mod stamp;
mod window_seed;

/// The literal-seed engine, re-exported for the one door that unions it with the
/// relational proof (`relational::proven_nonneg_locals`); every other consumer of
/// "is this local `>= 0`" reads that door, so the two engines meet once.
pub(in crate::hir_analyses) use nonneg::compute_nonneg_locals;
pub(crate) use run::run;
