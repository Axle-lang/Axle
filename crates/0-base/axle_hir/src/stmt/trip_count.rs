//! What sema proved about a loop's iteration count — stamped on
//! [`crate::HirLoopMeta`], read by codegen's back-edge branch weight.
//!
//! A back-edge `!prof` weight is a statement about how often the loop
//! continues rather than exits. Codegen has no way to establish that,
//! so the fact is proven once in `axle_sema_passes::hir_analyses::trip_count`
//! and transcribed here (CONV-001).
//!
//! The classification is deliberately coarse. A branch weight consumes
//! a *ratio*, not a count: LLVM's branch-probability analysis reads
//! `(taken, not_taken)` and saturates well before the numbers get
//! large. An upper bound on the iteration count is therefore the whole
//! of what a weight can use, and it is far cheaper to prove than an
//! exact count — so that is what this enum carries.

use std::num::NonZeroU32;

/// A proven upper bound on how many times a loop body runs, or nothing.
///
/// One-sided by construction: [`Unknown`](Self::Unknown) forfeits a
/// refinement and never mis-states one, so a prover that gives up costs
/// only the tighter weight. A stamped bound is a claim, and the only
/// claims made are the ones a literal-bounded range makes true by
/// construction.
///
/// Advisory: the sole consumer is a `!prof` metadata node, so a wrong
/// value pessimises block layout and never miscompiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum HirTripCount {
    /// Nothing proven about this loop's iteration count. Codegen keeps
    /// its untightened default back-edge weight.
    #[default]
    Unknown,
    /// The body runs at most `n` times. `n` is clamped to at least 1 at
    /// the stamping site: a loop proven to run *zero* times still visits
    /// its header once and leaves by the exit edge, which is exactly
    /// what the `n = 1` weighting says.
    AtMost(NonZeroU32),
}
